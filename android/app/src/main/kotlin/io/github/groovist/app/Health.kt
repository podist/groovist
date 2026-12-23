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
import androidx.compose.runtime.mutableIntStateOf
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
    openAlbum: (Long) -> Unit,
) {
    val library = LocalLibrary.current
    var health by remember { mutableStateOf<LibraryHealth?>(null) }
    var failed by remember { mutableStateOf(false) }
    // Bumped by a merge: read again.
    var merges by remember { mutableIntStateOf(0) }
    var open by rememberSaveable { mutableStateOf<Issue?>(null) }
    LaunchedEffect(library, merges) {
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
                    if (open == issue) IssueAlbums(core, h, issue, openAlbum) { merges++ }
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
    merged: () -> Unit,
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
            for (album in set) {
                SettingRow(album.title, albumLine(album)) { openAlbum(album.id) }
            }
            if (merges) MergeAction(core, set, merged)
            if (set.size > 1) Spacer(Modifier.height(Space.rowGap))
        }
    }
}

private fun albumLine(album: AlbumTile): String = listOfNotNull(album.artist.ifEmpty { null }, album.year?.toString()).joinToString(" · ")

/** Merges [set] by tag edits, as the core plans it, saying what it will set. */
@Composable
private fun MergeAction(
    core: App,
    set: List<AlbumTile>,
    merged: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var plan by remember(set) { mutableStateOf<Merge?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    var unwritten by remember { mutableStateOf<Unwritten?>(null) }
    val ids = set.map { it.id }
    LaunchedEffect(set) {
        plan =
            withContext(Dispatchers.IO) {
                try {
                    core.mergePlan(ids)
                } catch (_: AppException) {
                    null
                }
            }
    }
    val label =
        when (val p = plan) {
            is Merge.AlbumArtist -> stringResource(R.string.health_merge_artist, p.name)
            is Merge.Discs -> stringResource(R.string.health_merge_discs, p.albums.size)
            null -> return
        }
    Action(label) {
        if (!busy) {
            busy = true
            scope.launch {
                val writes =
                    withContext(Dispatchers.IO) {
                        try {
                            core.mergeAlbums(ids)
                        } catch (_: AppException) {
                            null
                        }
                    }
                busy = false
                failed = writes == null
                unwritten = writes?.takeIf { it.failed > 0u }?.let { Unwritten(false, it) }
                if (writes != null) merged()
            }
        }
    }
    val problem = if (failed) stringResource(R.string.tag_failed) else unwritten?.let { unwrittenText(it) }
    problem?.let { BasicText(it, style = Type.body.copy(color = accent)) }
}
