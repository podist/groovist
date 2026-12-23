// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.PlayerState
import io.github.groovist.app.core.QueueBlock
import io.github.groovist.app.core.QueueBlockKind
import io.github.groovist.app.core.QueueItem
import io.github.groovist.app.core.QueueView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext

/**
 * The queue (QUE-8), now playing's second page: the blocks in play order, the current one expanded with the playing
 * track in the accent, the others collapsed. A tap on a track or a later block plays from
 * it; a long press selects blocks, with `play next`, `remove` and `cancel` at the bottom.
 */
@Composable
fun QueuePane(
    core: App,
    player: StateFlow<PlayerState?>?,
    controls: Controls,
    shown: Boolean,
) {
    // Refetched whenever the queue changes, not on every position update.
    val version by produceState(0uL, player) {
        player?.map { it?.queueVersion ?: 0uL }?.distinctUntilChanged()?.collect { value = it }
    }
    val view by produceState<QueueView?>(null, version) {
        value = withContext(Dispatchers.IO) { runCatching { core.queueView() }.getOrNull() }
    }
    // Selected blocks; none once the screen isn't shown, and none that left the queue.
    var picked by remember { mutableStateOf(emptyList<ULong>()) }
    LaunchedEffect(shown) { if (!shown) picked = emptyList() }
    val ids = view?.blocks?.map { it.id }.orEmpty()
    val selected = picked.filter { it in ids }
    BackHandler(enabled = shown && selected.isNotEmpty() && !LocalSheetOpen.current) { picked = emptyList() }
    Box(Modifier.fillMaxSize()) {
        LazyColumn(
            Modifier.fillMaxSize(),
            // Room at the foot for the selection's actions over it.
            contentPadding = PaddingValues(top = 8.dp, bottom = Space.sectionGap + if (selected.isEmpty()) 0.dp else Space.actionRow),
        ) {
            val v = view ?: return@LazyColumn
            if (v.blocks.isEmpty()) {
                item(key = "empty") {
                    BasicText(
                        stringResource(R.string.queue_empty),
                        style = Type.body.copy(color = Palette.secondary),
                        modifier = Modifier.padding(horizontal = Space.margin),
                    )
                }
            }
            val selecting = selected.isNotEmpty()
            v.blocks.forEachIndexed { i, block ->
                item(key = "b${block.id}") {
                    val toggle = { picked = selected.toggled(block.id) }
                    BlockRow(block, block.id in selected, selecting, toggle) {
                        when {
                            selecting -> toggle()
                            // The current block: its tracks are below.
                            i > 0 -> controls.skipTo(block.id, 0u)
                        }
                    }
                }
                if (i == 0) {
                    itemsIndexed(v.tracks, key = { _, t -> "t${t.block}:${t.index}" }) { j, item ->
                        val current = v.current?.toInt()
                        QueueTrackRow(item, block.artist, playing = j == current, played = current != null && j < current) {
                            controls.skipTo(item.block, item.index)
                        }
                    }
                }
            }
        }
        if (selected.isNotEmpty()) {
            SelectionBar(
                Modifier.align(Alignment.BottomCenter),
                listOf(
                    stringResource(R.string.action_play_next) to {
                        core.moveBlocksNext(selected)
                        picked = emptyList()
                    },
                    stringResource(R.string.action_remove) to {
                        controls.removeBlocks(selected)
                        picked = emptyList()
                    },
                    stringResource(R.string.action_cancel) to { picked = emptyList() },
                ),
            )
        }
    }
}

/** A block: its cover, then its title (in the accent when selected) and “artist · N tracks”. */
@Composable
private fun BlockRow(
    block: QueueBlock,
    picked: Boolean,
    selecting: Boolean,
    toggle: () -> Unit,
    open: () -> Unit,
) {
    val playlist = stringResource(R.string.queue_playlist)
    val title =
        when (block.kind) {
            QueueBlockKind.ALBUM -> albumTitle(block.title)
            QueueBlockKind.SHUFFLE -> stringResource(R.string.queue_shuffle)
            // A deleted one has no name left.
            QueueBlockKind.PLAYLIST -> block.title.ifEmpty { playlist }
            QueueBlockKind.TRACK -> block.title
        }
    val who =
        when (block.kind) {
            QueueBlockKind.ALBUM -> block.artist
            QueueBlockKind.SHUFFLE -> block.title.ifEmpty { stringResource(R.string.queue_all_songs) }
            QueueBlockKind.PLAYLIST -> playlist
            QueueBlockKind.TRACK -> block.artist
        }
    // A song alone says so in place of its count.
    val count =
        if (block.kind == QueueBlockKind.TRACK) {
            stringResource(R.string.queue_song)
        } else {
            pluralStringResource(R.plurals.album_tracks, block.trackCount.toInt(), block.trackCount.toInt())
        }
    val caption = listOf(who, count).filter { it.isNotEmpty() }.joinToString(" · ")
    val selectedText = stringResource(R.string.state_selected)
    val selectLabel = stringResource(R.string.action_select)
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
        Mosaic(title, block.coverPaths, BLOCK_ART)
        Column(Modifier.padding(start = Space.rowGap)) {
            BasicText(
                title,
                style = if (picked) Type.listTitle.copy(color = accent) else Type.listTitle,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            BasicText(caption, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

private val BLOCK_ART = 56.dp

/** A track of the current block: the playing one in the accent, those played in grey. */
@Composable
private fun QueueTrackRow(
    item: QueueItem,
    // The block's artist: a track's own shows only when it differs (a compilation, a shuffle).
    blockArtist: String,
    playing: Boolean,
    played: Boolean,
    play: () -> Unit,
) {
    val color =
        when {
            playing -> accent
            played -> Palette.secondary
            else -> Palette.primary
        }
    Row(
        Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .tiltPressable(onClick = play)
            .heightIn(min = Space.touch)
            .padding(start = Space.margin + BLOCK_ART + Space.rowGap, end = Space.margin, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Column(Modifier.weight(1f)) {
            BasicText(item.track.title, style = Type.item.copy(color = color), maxLines = 2, overflow = TextOverflow.Ellipsis)
            item.track.artist.takeIf { it.isNotEmpty() && it != blockArtist }?.let {
                BasicText(it, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        BasicText(
            trackLength(item.track.durationMs),
            style = Type.item.copy(color = Palette.secondary),
            modifier = Modifier.padding(start = 12.dp),
        )
    }
}
