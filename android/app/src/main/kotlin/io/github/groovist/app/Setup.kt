// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.MatchReport

/**
 * First run and restore (design notes): the music folders and nothing else. After a restore
 * the folders it names come back without their grants: each is picked again (a tap), or
 * another one added. `done` once one can be read.
 */
@Composable
fun FoldersScreen(
    scanner: Scanner,
    restored: Boolean,
    done: () -> Unit,
) {
    val folders by scanner.folders.collectAsState()
    LaunchedEffect(scanner) { scanner.refreshFolders() }
    val pick =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
            if (tree != null) scanner.addFolder(tree)
        }
    // A pick takes the grant then scans: the scan's state says when to look again.
    val state by scanner.state.collectAsState()
    val readable = remember(folders, state) { folders.filter { scanner.permitted(it) } }
    LazyColumn(Modifier.fillMaxSize().background(Palette.background)) {
        item(key = "title") {
            BasicText(
                stringResource(R.string.setup_title),
                style = Type.display.copy(color = Palette.ghost),
                maxLines = 1,
                softWrap = false,
                modifier = Modifier.padding(start = Space.margin).semantics { heading() },
            )
            BasicText(
                stringResource(if (restored) R.string.setup_restored else R.string.setup_first_run),
                style = Type.body.copy(color = Palette.secondary),
                modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
            )
        }
        for (folder in folders) {
            item(key = folder.docId) {
                val ok = folder in readable
                Box(Modifier.padding(horizontal = Space.margin)) {
                    SettingRow(
                        folderName(folder.docId),
                        stringResource(if (ok) R.string.setup_connected else R.string.folder_unreachable),
                        onClick = if (ok) null else ({ pick.launch(null) }),
                    )
                }
            }
        }
        item(key = "actions") {
            // What settings would say of a pick refused or a scan failed.
            val notice by scanner.notice.collectAsState()
            val problem =
                when (val n = notice) {
                    is FolderNotice.Inside -> stringResource(R.string.folder_inside, folderName(n.folder), folderName(n.outer))
                    is FolderNotice.Replaced ->
                        stringResource(R.string.folder_replaced, folderName(n.folder), n.inner.joinToString(", ") { folderName(it) })
                    null -> (state as? ScanState.Failed)?.let { stringResource(R.string.crash_failed, it.message) }
                }
            problem?.let {
                BasicText(
                    it,
                    style = Type.body.copy(color = Palette.secondary),
                    modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
                )
            }
            Spacer(Modifier.height(Space.rowGap))
            Action(stringResource(R.string.setup_pick), Modifier.padding(start = Space.margin)) { pick.launch(null) }
            if (readable.isNotEmpty()) Action(stringResource(R.string.setup_done), Modifier.padding(start = Space.margin), onClick = done)
        }
    }
}

/**
 * After a restore, once the folders are scanned (BAK-5): how many playlist entries (and tag
 * edits) were found, and the entries that weren't.
 */
@Composable
fun MatchReportScreen(
    report: MatchReport,
    dismiss: () -> Unit,
) {
    LazyColumn(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .padding(horizontal = Space.margin),
    ) {
        item(key = "title") {
            BasicText(
                stringResource(R.string.report_title),
                style = Type.title,
                modifier = Modifier.padding(top = 20.dp).semantics { heading() },
            )
            BasicText(
                pluralStringResource(
                    R.plurals.report_entries,
                    report.entries.toInt(),
                    report.matchedEntries.toInt(),
                    report.entries.toInt(),
                ),
                style = Type.body,
                modifier = Modifier.padding(top = Space.rowGap),
            )
            if (report.edits > 0u) {
                BasicText(
                    pluralStringResource(R.plurals.report_edits, report.edits.toInt(), report.matchedEdits.toInt(), report.edits.toInt()),
                    style = Type.body,
                )
            }
            if (report.missing.isNotEmpty()) {
                BasicText(
                    stringResource(R.string.report_missing),
                    style = Type.item,
                    modifier = Modifier.padding(top = Space.rowGap, bottom = 4.dp),
                )
            }
        }
        report.missing.forEachIndexed { i, m ->
            item(key = "m$i") {
                val title = if (m.isAlbum) albumTitle(m.title) else m.title
                BasicText(
                    listOf(m.playlist, title, m.artist).filter { it.isNotEmpty() }.joinToString(" · "),
                    style = Type.body.copy(color = Palette.secondary),
                    modifier = Modifier.padding(vertical = 2.dp),
                )
            }
        }
        item(key = "ok") {
            Action(stringResource(R.string.report_ok), Modifier.padding(top = Space.rowGap), onClick = dismiss)
            Spacer(Modifier.height(Space.sectionGap))
        }
    }
}
