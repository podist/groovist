// SPDX-License-Identifier: MIT
// Lyrics in now playing, in place of the art (PLY-14): the file's own, else LRCLIB's, asked
// only while shown (ONL-11). Synced lines follow the song; taps on them do nothing.
package io.github.groovist.app

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.LyricLine
import io.github.groovist.app.core.LyricsSource
import io.github.groovist.app.core.NetException
import io.github.groovist.app.core.TrackLyrics
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** Track [trackId]'s lyrics, [positionMs] into it, filling [modifier]. */
@Composable
internal fun LyricsPane(
    core: App,
    trackId: Long,
    positionMs: Long,
    modifier: Modifier,
) {
    // Bumped by `search again`: LRCLIB is asked again rather than its kept answer used.
    var searches by remember(trackId) { mutableIntStateOf(0) }
    // Null while asking.
    var lyrics by remember(trackId) { mutableStateOf<TrackLyrics?>(null) }
    // "looking up lyrics…" only once it takes a moment: the file's own come at once.
    var slow by remember(trackId) { mutableStateOf(false) }
    LaunchedEffect(trackId, searches) {
        lyrics = null
        lyrics =
            withContext(Dispatchers.IO) {
                try {
                    core.lyrics(trackId, searches > 0)
                } catch (e: NetException) {
                    // The library failing isn't LRCLIB's fault: say only that there are none.
                    if (e is NetException.App) TrackLyrics.Nothing(false) else TrackLyrics.Unreachable
                }
            }
    }
    LaunchedEffect(trackId, searches) {
        slow = false
        delay(SLOW_MS)
        slow = true
    }
    val again: () -> Unit = { searches++ }
    Box(modifier.padding(horizontal = Space.margin)) {
        when (val l = lyrics) {
            null -> if (slow) Note(stringResource(R.string.lyrics_asking))
            is TrackLyrics.Found -> Lines(l, positionMs, again)
            is TrackLyrics.Instrumental ->
                Column {
                    Note(stringResource(R.string.lyrics_instrumental))
                    Action(stringResource(R.string.fix_search_again), onClick = again)
                }
            is TrackLyrics.Nothing ->
                Column {
                    Note(stringResource(if (l.asked) R.string.lyrics_none else R.string.lyrics_none_in_file))
                    if (l.asked) Action(stringResource(R.string.fix_search_again), onClick = again)
                }
            is TrackLyrics.Unreachable ->
                Column {
                    Note(stringResource(R.string.lyrics_unreachable))
                    Action(stringResource(R.string.fix_search_again), onClick = again)
                }
        }
    }
}

/** The lines: synced ones with the current one white and kept a third of the way down. */
@Composable
private fun Lines(
    lyrics: TrackLyrics.Found,
    positionMs: Long,
    again: () -> Unit,
) {
    val list = rememberLazyListState()
    val current = if (lyrics.synced) currentLine(lyrics.lines, positionMs) else -1
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val third = with(LocalDensity.current) { (maxHeight / 3).roundToPx() }
        // Each new line scrolls to it, unless a finger is scrolling; the next line follows again.
        LaunchedEffect(current) {
            if (current >= 0 && !list.isScrollInProgress) list.animateScrollToItem(current, -third)
        }
        LazyColumn(Modifier.fillMaxSize(), state = list) {
            itemsIndexed(lyrics.lines) { i, line ->
                if (line.text.isEmpty()) {
                    Spacer(Modifier.height(LINE_GAP))
                } else {
                    BasicText(
                        line.text,
                        style = Type.item.copy(color = if (!lyrics.synced || i == current) Palette.primary else Palette.secondary),
                        modifier = Modifier.fillMaxWidth().padding(vertical = if (lyrics.synced) 4.dp else 1.dp),
                    )
                }
            }
            if (lyrics.source == LyricsSource.LRCLIB) {
                item {
                    Column(Modifier.padding(top = Space.sectionGap, bottom = Space.margin)) {
                        BasicText(stringResource(R.string.lyrics_from_lrclib), style = Type.meta)
                        Action(stringResource(R.string.fix_search_again), onClick = again)
                    }
                }
            }
        }
    }
}

/** A line of grey text. */
@Composable
private fun Note(text: String) {
    BasicText(text, style = Type.body.copy(color = Palette.secondary), modifier = Modifier.padding(vertical = 8.dp))
}

/** The index of the line playing at [positionMs]: the last to have started; -1 before the first. */
internal fun currentLine(
    lines: List<LyricLine>,
    positionMs: Long,
): Int {
    var lo = 0
    var hi = lines.size
    // The first line starting after the position.
    while (lo < hi) {
        val mid = (lo + hi) / 2
        if (lines[mid].atMs.toLong() <= positionMs) lo = mid + 1 else hi = mid
    }
    return lo - 1
}

private const val SLOW_MS = 300L
private val LINE_GAP = 16.dp
