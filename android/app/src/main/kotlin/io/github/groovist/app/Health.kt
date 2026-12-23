// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.FileWrites
import io.github.groovist.app.core.LibraryHealth
import io.github.groovist.app.core.Merge
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The health issues, in the order the screen lists them. */
private enum class Issue { NO_YEAR, ARTIST_SPLITS, SPLIT_DISCS, DUPLICATES, NO_ART, NO_TRACK_NUMBER }

/**
 * Library health (HLT-1, HLT-2): each issue with its count; tapped, its albums, each opening
 * its page (to edit), and for albums that should be one, a merge.
 */
@Composable
internal fun HealthScreen(
    core: App,
    scanner: Scanner,
    openAlbum: (Long) -> Unit,
) {
    // A merge regroups through the scanner, which bumps this: read again.
    val library = LocalLibrary.current
    var health by remember { mutableStateOf<LibraryHealth?>(null) }
    var failed by remember { mutableStateOf(false) }
    var open by rememberSaveable { mutableStateOf<Issue?>(null) }
    val scope = rememberCoroutineScope()
    var merging by remember { mutableStateOf(false) }
    // What the last merge left to say: it failed, or files weren't written.
    var outcome by remember { mutableStateOf<MergeOutcome?>(null) }
    val merge = { ids: List<Long>, plan: Merge ->
        if (!merging) {
            merging = true
            scope.launch {
                val done = scanner.regroup { Merged(core.mergeAlbums(ids, plan)) }
                outcome =
                    if (done == null) {
                        MergeOutcome.Failed
                    } else {
                        done.writes?.takeIf { it.failed > 0u }?.let { MergeOutcome.Unwritten(Unwritten(false, it)) }
                    }
                merging = false
            }
        }
    }
    LaunchedEffect(library) {
        withContext(Dispatchers.IO) {
            try {
                health = core.libraryHealth()
                failed = false
            } catch (_: AppException) {
                failed = true
            }
        }
    }
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = Space.margin, vertical = 20.dp),
    ) {
        BasicText(stringResource(R.string.health), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        val problem =
            when (val o = outcome) {
                MergeOutcome.Failed -> stringResource(R.string.tag_failed)
                is MergeOutcome.Unwritten -> unwrittenText(o.unwritten)
                null -> null
            }
        problem?.let {
            BasicText(it, style = Type.body.copy(color = accent), modifier = Modifier.padding(bottom = Space.rowGap))
        }
        val h = health
        when {
            failed -> BasicText(stringResource(R.string.health_failed), style = Type.body)
            h == null -> BasicText(stringResource(R.string.health_checking), style = Type.body.copy(color = Palette.secondary))
            else ->
                for (issue in Issue.entries) {
                    val (name, count) = issueName(h, issue)
                    SettingRow(name, stringResource(if (count == 0) R.string.health_none else R.string.health_review)) {
                        open = if (open == issue || count == 0) null else issue
                    }
                    if (open == issue) IssueAlbums(core, h, issue, openAlbum, merge)
                }
        }
    }
}

/** An issue's line and how many it affects. */
@Composable
private fun issueName(
    h: LibraryHealth,
    issue: Issue,
): Pair<String, Int> {
    val (plural, count) =
        when (issue) {
            Issue.NO_YEAR -> R.plurals.health_no_year to h.noYear.size
            Issue.ARTIST_SPLITS -> R.plurals.health_artist_splits to h.artistSplits.size
            Issue.SPLIT_DISCS -> R.plurals.health_split_discs to h.splitDiscs.size
            Issue.DUPLICATES -> R.plurals.health_duplicates to h.duplicates.size
            Issue.NO_ART -> R.plurals.health_no_art to h.noArt.size
            Issue.NO_TRACK_NUMBER -> R.plurals.health_no_track_number to h.tracksWithoutNumber.toInt()
        }
    return pluralStringResource(plural, count, count) to count
}

/** An issue's albums: one by one, or in sets that should be one album, each with its merge. */
@Composable
private fun IssueAlbums(
    core: App,
    h: LibraryHealth,
    issue: Issue,
    openAlbum: (Long) -> Unit,
    merge: (List<Long>, Merge) -> Unit,
) {
    val sets =
        when (issue) {
            Issue.NO_YEAR -> h.noYear.map { listOf(it) }
            Issue.ARTIST_SPLITS -> h.artistSplits
            Issue.SPLIT_DISCS -> h.splitDiscs
            Issue.DUPLICATES -> h.duplicates
            Issue.NO_ART -> h.noArt.map { listOf(it) }
            Issue.NO_TRACK_NUMBER -> h.noTrackNumber.map { listOf(it) }
        }
    val merges = issue == Issue.ARTIST_SPLITS || issue == Issue.SPLIT_DISCS
    Column(Modifier.padding(start = Space.rowGap)) {
        for (set in sets) {
            // Keyed by its albums: a merged set's place doesn't pass its state on.
            key(set.map { it.id }) {
                for (album in set) {
                    SettingRow(album.title, albumLine(album)) { openAlbum(album.id) }
                }
                if (merges) MergeAction(core, set, merge)
                if (set.size > 1) Spacer(Modifier.height(Space.rowGap))
            }
        }
    }
}

private fun albumLine(album: AlbumTile): String = listOfNotNull(album.artist.ifEmpty { null }, album.year?.toString()).joinToString(" · ")

/** A merge's outcome, when there's something to say. */
private sealed interface MergeOutcome {
    data object Failed : MergeOutcome

    data class Unwritten(
        val unwritten: io.github.groovist.app.Unwritten,
    ) : MergeOutcome
}

/** What [App.mergeAlbums] gave: null writes if the library changed and nothing merged. */
private class Merged(
    val writes: FileWrites?,
)

/** [set]'s merge, saying what it will set; [merge] makes it. */
@Composable
private fun MergeAction(
    core: App,
    set: List<AlbumTile>,
    merge: (List<Long>, Merge) -> Unit,
) {
    val ids = set.map { it.id }
    var plan by remember(ids) { mutableStateOf<Merge?>(null) }
    LaunchedEffect(ids) {
        plan =
            withContext(Dispatchers.IO) {
                try {
                    core.mergePlan(ids)
                } catch (_: AppException) {
                    null
                }
            }
    }
    val p = plan ?: return
    val label =
        when (p) {
            is Merge.AlbumArtist -> stringResource(R.string.health_merge_artist, p.name)
            is Merge.Discs -> stringResource(R.string.health_merge_discs, p.count.toInt())
        }
    Action(label) { merge(ids, p) }
}
