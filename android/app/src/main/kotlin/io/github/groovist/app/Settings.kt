// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.clearCrashReports
import io.github.groovist.app.core.crashReportCount
import io.github.groovist.app.core.exportCrashReports
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.IOException

/** Settings (design notes, "Settings"), in sections: library and crash reports so far. */
@Composable
fun SettingsScreen(
    crashDir: String,
    scanner: Scanner,
) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        BasicText(stringResource(R.string.settings), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        LibrarySection(scanner)
        Spacer(Modifier.height(Space.sectionGap))
        CrashSection(crashDir)
    }
}

/**
 * The music folders (LIB-1): each picked through the system's folder picker, removed with
 * two taps; then a rescan (LIB-3) with what the scanner is doing.
 */
@Composable
private fun LibrarySection(scanner: Scanner) {
    val state by scanner.state.collectAsState()
    val folders by scanner.folders.collectAsState()
    var removing by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(scanner) { scanner.refreshFolders() }
    val pick =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
            if (tree != null) scanner.addFolder(tree)
        }
    val unreachable = (state as? ScanState.Done)?.unreachable.orEmpty()
    SectionTitle(stringResource(R.string.settings_library))
    for (folder in folders) {
        val value =
            when {
                removing == folder.docId -> stringResource(R.string.folder_remove_confirm)
                folder.docId in unreachable -> stringResource(R.string.folder_unreachable)
                else -> stringResource(R.string.folder_value)
            }
        SettingRow(folderName(folder.docId), value) {
            when {
                removing == folder.docId -> {
                    removing = null
                    scanner.removeFolder(folder)
                }
                folder.docId in unreachable -> pick.launch(null)
                else -> removing = folder.docId
            }
        }
    }
    val notice by scanner.notice.collectAsState()
    val addValue =
        when (val n = notice) {
            is FolderNotice.Inside -> stringResource(R.string.folder_inside, folderName(n.folder), folderName(n.outer))
            is FolderNotice.Replaced ->
                stringResource(R.string.folder_replaced, folderName(n.folder), n.inner.joinToString(", ") { folderName(it) })
            null -> stringResource(R.string.folder_add_value)
        }
    SettingRow(stringResource(R.string.folder_add), addValue) {
        removing = null
        pick.launch(null)
    }
    val scanValue =
        when (val s = state) {
            ScanState.Idle -> stringResource(R.string.scan_idle)
            ScanState.Listing -> stringResource(R.string.scan_listing)
            is ScanState.Reading -> stringResource(R.string.scan_reading, s.done, s.total)
            is ScanState.Done -> pluralStringResource(R.plurals.scan_done, s.tracks.toInt(), s.tracks.toInt())
            is ScanState.Failed -> stringResource(R.string.crash_failed, s.message)
        }
    SettingRow(stringResource(R.string.scan_rescan), scanValue) {
        removing = null
        scanner.scan()
    }
    val showUnknown by scanner.showUnknown.collectAsState()
    val unknownValue = stringResource(if (showUnknown) R.string.unknown_shown else R.string.unknown_hidden)
    SettingRow(stringResource(R.string.unknown_files), unknownValue) {
        removing = null
        scanner.setShowUnknown(!showUnknown)
    }
}

/**
 * A folder's name for people: its path on its volume ("Music/Rock"), from its key
 * (`authority/documentId`, see [Scanner]).
 */
private fun folderName(key: String): String {
    val id = key.substringAfter('/')
    return id.substringAfter(':').ifEmpty { id }
}

/** What the crash rows last did, shown in place of their usual value. */
private sealed interface CrashResult {
    data object Exported : CrashResult

    data class Failed(
        val message: String,
    ) : CrashResult
}

/**
 * Crash reports (PRV-9): saved to a file the user picks, through the system's file picker,
 * then deleted from the phone if they want. Nothing is sent anywhere. `clear` asks for a
 * second tap, and one export or clear runs at a time.
 */
@Composable
private fun CrashSection(dir: String) {
    var count by remember { mutableStateOf<UInt?>(null) }
    var result by remember { mutableStateOf<CrashResult?>(null) }
    var busy by remember { mutableStateOf(false) }
    var confirming by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    // The app's context, not the activity's: the write can outlast this screen.
    val context = LocalContext.current.applicationContext

    suspend fun recount() {
        try {
            count = withContext(Dispatchers.IO) { crashReportCount(dir) }
        } catch (e: AppException) {
            result = CrashResult.Failed(e.message.orEmpty())
        }
    }

    /** Runs [work] unless an export or clear is already running. */
    fun once(work: suspend () -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                work()
            } finally {
                busy = false
            }
        }
    }
    LaunchedEffect(dir) { recount() }
    val save =
        rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(CRASH_TYPE)) { uri ->
            if (uri == null) return@rememberLauncherForActivityResult
            once { result = withContext(Dispatchers.IO) { export(context, dir, uri) } }
        }
    SectionTitle(stringResource(R.string.settings_crash))
    val failed = (result as? CrashResult.Failed)?.let { stringResource(R.string.crash_failed, it.message) }
    val n = count
    if (n == null) {
        // Still counting, or the count failed: then say so.
        failed?.let { SettingRow(stringResource(R.string.crash_export), it) }
        return
    }
    if (n == 0u) {
        SettingRow(stringResource(R.string.crash_none), failed ?: stringResource(R.string.crash_none_value))
        return
    }
    val saved = pluralStringResource(R.plurals.crash_count, n.toInt(), n.toInt())
    val exported = if (result == CrashResult.Exported) stringResource(R.string.crash_exported) else null
    SettingRow(stringResource(R.string.crash_export), failed ?: exported ?: saved) {
        confirming = false
        if (!busy) save.launch(CRASH_NAME)
    }
    val clearValue =
        if (confirming) {
            pluralStringResource(R.plurals.crash_clear_confirm, n.toInt(), n.toInt())
        } else {
            stringResource(R.string.crash_clear_value)
        }
    SettingRow(stringResource(R.string.crash_clear), clearValue) {
        if (!confirming) {
            confirming = true
            return@SettingRow
        }
        confirming = false
        once {
            result =
                try {
                    withContext(Dispatchers.IO) { clearCrashReports(dir) }
                    null
                } catch (e: AppException) {
                    CrashResult.Failed(e.message.orEmpty())
                }
            recount()
        }
    }
}

/**
 * Writes every report to [uri], which the file picker has just created. On failure the
 * file is deleted again, so no empty or partial file is left behind.
 */
private fun export(
    context: Context,
    dir: String,
    uri: Uri,
): CrashResult {
    val resolver = context.contentResolver
    val failure =
        try {
            val text = exportCrashReports(dir)
            // "wt": some providers don't truncate on "w", leaving an older, longer file's tail.
            val out = resolver.openOutputStream(uri, "wt") ?: throw IOException(uri.toString())
            out.use { it.write(text.encodeToByteArray()) }
            return CrashResult.Exported
        } catch (e: AppException) {
            e
        } catch (e: IOException) {
            e
        } catch (e: SecurityException) {
            // The provider withdrew the grant, or is gone.
            e
        } catch (e: IllegalArgumentException) {
            e
        }
    try {
        DocumentsContract.deleteDocument(resolver, uri)
    } catch (_: Exception) {
        // Best effort: the provider may not allow it.
    }
    return CrashResult.Failed(failure.message.orEmpty())
}

private const val CRASH_TYPE = "text/plain"
private const val CRASH_NAME = "groovist-crashes.txt"

@Composable
private fun SectionTitle(text: String) {
    BasicText(text, style = Type.item.copy(color = accent))
}
