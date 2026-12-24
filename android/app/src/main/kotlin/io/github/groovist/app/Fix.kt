// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.FileWrites
import io.github.groovist.app.core.FixCandidate
import io.github.groovist.app.core.FixPreview
import io.github.groovist.app.core.NetException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * `update album info` (MET-6): MusicBrainz's releases that might be the album, best first; one
 * tapped shows what it would change, field by field; `apply` makes the edits and goes back.
 */
@Composable
internal fun FixScreen(
    core: App,
    scanner: Scanner,
    album: Long,
    done: () -> Unit,
) {
    // Bumped by `search again`: asks MusicBrainz rather than use kept answers.
    var searches by remember { mutableIntStateOf(0) }
    var step by remember { mutableStateOf<FixStep>(FixStep.Working) }
    var candidates by remember { mutableStateOf<List<FixCandidate>>(emptyList()) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(searches) {
        step = FixStep.Working
        step =
            withContext(Dispatchers.IO) {
                try {
                    candidates = core.fixCandidates(album, searches > 0)
                    FixStep.Candidates
                } catch (e: NetException) {
                    FixStep.Failed(e)
                }
            }
    }
    val preview = { release: String ->
        step = FixStep.Working
        scope.launch {
            step =
                withContext(Dispatchers.IO) {
                    try {
                        core.fixPreview(album, release)?.let { FixStep.Preview(it) } ?: FixStep.Changed
                    } catch (e: NetException) {
                        FixStep.Failed(e)
                    }
                }
        }
    }
    val apply = { release: String, cover: Boolean ->
        step = FixStep.Working
        scope.launch {
            val fixed =
                scanner.regroup {
                    try {
                        Fixed(core.fixAlbum(album, release, cover))
                    } catch (e: NetException) {
                        null
                    }
                }
            val writes = fixed?.writes
            step =
                when {
                    fixed == null -> FixStep.Failed(null)
                    writes == null -> FixStep.Changed
                    writes.failed > 0u -> FixStep.Unwritten(writes)
                    else -> {
                        done()
                        FixStep.Working
                    }
                }
        }
    }
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        BasicText(stringResource(R.string.fix_album), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        when (val s = step) {
            FixStep.Working -> Note(stringResource(R.string.fix_asking))
            is FixStep.Failed -> {
                Note(failure(s.error), accent)
                Action(stringResource(R.string.fix_search_again)) { searches++ }
            }
            FixStep.Changed -> {
                Note(stringResource(R.string.fix_changed), accent)
                Action(stringResource(R.string.fix_search_again)) { searches++ }
            }
            is FixStep.Unwritten -> {
                Note(unwrittenText(Unwritten(false, s.writes)), accent)
                Action(stringResource(R.string.action_done), onClick = done)
            }
            FixStep.Candidates -> {
                if (candidates.isEmpty()) Note(stringResource(R.string.fix_none))
                for (c in candidates) {
                    SettingRow(c.title, candidateLine(c)) { preview(c.id) }
                }
                Spacer(Modifier.height(Space.rowGap))
                Action(stringResource(R.string.fix_search_again)) { searches++ }
            }
            is FixStep.Preview -> PreviewRows(s.preview, { cover -> apply(s.preview.releaseId, cover) }) { step = FixStep.Candidates }
        }
    }
}

/** What fixing would change: the album's fields, then each track's title and artist. */
@Composable
private fun PreviewRows(
    p: FixPreview,
    apply: (cover: Boolean) -> Unit,
    back: () -> Unit,
) {
    // The release's cover, used unless tapped off (ONL-4).
    var cover by remember(p.releaseId) { mutableStateOf(p.coverPath != null) }
    p.mostOffMs?.let { Note(lengthsText(it)) }
    p.coverPath?.let { path ->
        thumbnail(path)?.let { Image(it, contentDescription = null, modifier = Modifier.size(COVER_PREVIEW)) }
        SettingRow(
            stringResource(R.string.fix_cover),
            stringResource(if (cover) R.string.fix_cover_on else R.string.fix_cover_off),
        ) { cover = !cover }
    }
    for (f in p.album) {
        SettingRow(fieldName(f.field), change(f.now, f.new))
    }
    Spacer(Modifier.height(Space.rowGap))
    for (t in p.tracks) {
        val number = if (p.tracks.any { it.disc > 1u }) "${t.disc}.${t.number}" else "${t.number}"
        SettingRow(
            stringResource(R.string.fix_track, number, t.newTitle),
            listOf(change(t.nowTitle, t.newTitle), change(t.nowArtist, t.newArtist)).joinToString("\n"),
        )
    }
    Spacer(Modifier.height(Space.rowGap))
    Action(stringResource(R.string.fix_apply)) { apply(cover) }
    Action(stringResource(R.string.action_back), onClick = back)
}

/** How big the release's cover shows in the preview. */
private val COVER_PREVIEW = 160.dp

/** “was → now”, or the value alone when it stays. */
@Composable
private fun change(
    now: String?,
    new: String,
): String {
    val shown = new.ifEmpty { stringResource(R.string.fix_empty) }
    return when (now) {
        new -> stringResource(R.string.fix_same, shown)
        null -> stringResource(R.string.fix_change, stringResource(R.string.fix_varies), shown)
        else -> stringResource(R.string.fix_change, now.ifEmpty { stringResource(R.string.fix_empty) }, shown)
    }
}

/** “Band · 2001 · GB · CD · 11 tracks · 11 of 11 titles match · lengths within 2 s”. */
@Composable
internal fun candidateLine(c: FixCandidate): String {
    val parts = mutableListOf<String>()
    if (c.artist.isNotEmpty()) parts += c.artist
    if (c.date.isNotEmpty()) parts += c.date
    if (c.country.isNotEmpty()) parts += c.country
    if (c.format.isNotEmpty()) parts += c.format
    parts += pluralStringResource(R.plurals.fix_tracks, c.trackCount.toInt(), c.trackCount.toInt())
    c.titlesMatched?.let { parts += pluralStringResource(R.plurals.fix_titles, c.trackCount.toInt(), it.toInt(), c.trackCount.toInt()) }
    c.mostOffMs?.let { parts += lengthsText(it) }
    return parts.joinToString(" · ")
}

@Composable
private fun lengthsText(offMs: UInt): String {
    val s = ((offMs.toInt() + 999) / 1000)
    return pluralStringResource(R.plurals.fix_lengths, s, s)
}

@Composable
internal fun failure(e: NetException?): String =
    stringResource(
        when (e) {
            is NetException.Off -> R.string.fix_off
            is NetException.Unreachable -> R.string.fix_unreachable
            is NetException.Status, is NetException.NotAllowed -> R.string.fix_refused
            else -> R.string.tag_failed
        },
    )

@Composable
internal fun Note(
    text: String,
    color: androidx.compose.ui.graphics.Color = Palette.secondary,
) {
    BasicText(text, style = Type.body.copy(color = color), modifier = Modifier.padding(bottom = Space.rowGap))
}

private sealed interface FixStep {
    data object Working : FixStep

    data object Candidates : FixStep

    data class Preview(
        val preview: FixPreview,
    ) : FixStep

    /** The album no longer has the release's track count: nothing was changed. */
    data object Changed : FixStep

    data class Unwritten(
        val writes: FileWrites,
    ) : FixStep

    data class Failed(
        val error: NetException?,
    ) : FixStep
}

/** What [App.fixAlbum] gave: null writes if the album no longer matched. */
private class Fixed(
    val writes: FileWrites?,
)
