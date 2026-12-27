// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.audiofx.AudioEffect
import android.net.Uri
import android.provider.DocumentsContract
import android.util.Log
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.MusicFolder
import io.github.groovist.app.core.ReplayGain
import io.github.groovist.app.core.ReplayGainMode
import io.github.groovist.app.core.clearCrashReports
import io.github.groovist.app.core.crashReportCount
import io.github.groovist.app.core.exportCrashReports
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException
import java.time.LocalDate

/** Settings (design notes, "Settings"), in sections: library, playback and crash reports so far. */
@Composable
fun SettingsScreen(
    crashDir: String,
    core: App,
    scanner: Scanner,
    // Bumped each time a page opened from here covers settings: a pending second tap is disarmed.
    visit: Int,
    openHealth: () -> Unit,
    openRequestLog: () -> Unit,
    openFixAll: () -> Unit,
    openLicences: () -> Unit,
) {
    CompositionLocalProvider(LocalSettingsVisit provides visit) {
        // A list picker covers the settings while open.
        var picker by remember { mutableStateOf<Picker?>(null) }
        // Bumped by an import: the sections read their settings again.
        var imports by remember { mutableIntStateOf(0) }
        var autoHelp by remember { mutableStateOf(false) }
        Box(Modifier.fillMaxSize()) {
            Column(
                Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
            ) {
                BasicText(stringResource(R.string.settings), style = Type.title)
                Spacer(Modifier.height(Space.rowGap))
                LibrarySection(scanner)
                SettingRow(
                    stringResource(R.string.health_row),
                    stringResource(R.string.health_row_value),
                    opens = true,
                    onClick = openHealth,
                )
                DataRows(core, scanner) { imports++ }
                Spacer(Modifier.height(Space.sectionGap))
                key(imports) {
                    PlaybackSection(core) { picker = it }
                    Spacer(Modifier.height(Space.sectionGap))
                    LookSection { picker = it }
                }
                OnlineSection(core, openRequestLog, openFixAll)
                AndroidAutoSection { autoHelp = true }
                Spacer(Modifier.height(Space.sectionGap))
                SectionTitle(stringResource(R.string.settings_about))
                SettingRow(stringResource(R.string.licences), stringResource(R.string.licences_value), opens = true, onClick = openLicences)
                Spacer(Modifier.height(Space.sectionGap))
                CrashSection(crashDir)
            }
            if (autoHelp) AndroidAutoHelp { autoHelp = false }
            picker?.let { p ->
                ListPicker(p.title, p.options, p.selected, {
                    picker = null
                    p.pick(it)
                }) { picker = null }
            }
        }
    }
}

/** A list picker's contents: [pick] gets the index chosen. */
private class Picker(
    val title: String,
    val options: List<String>,
    val selected: Int,
    val pick: (Int) -> Unit,
)

/** The ReplayGain modes in the order the picker lists them. */
private val MODES = listOf(ReplayGainMode.OFF, ReplayGainMode.SMART, ReplayGainMode.TRACK, ReplayGainMode.ALBUM)

/** The preamp's steps, dB (the core holds it to ±12). */
private val PREAMPS = (-12..12).toList()

/**
 * ReplayGain's mode and preamp (PLY-6), and the phone's equalizer (PLY-7) when it has one,
 * opened on the player's audio session.
 */
@Composable
private fun PlaybackSection(
    core: App,
    open: (Picker) -> Unit,
) {
    val context = LocalContext.current
    var gain by remember { mutableStateOf(runCatching { core.replaygain() }.getOrNull()) }

    fun store(new: ReplayGain) {
        runCatching { core.setReplaygain(new) }
            .onSuccess { gain = new }
            .onFailure { Log.w(TAG, "replaygain not stored", it) }
    }
    SectionTitle(stringResource(R.string.settings_playback))
    gain?.let { g ->
        val names = MODES.map { stringResource(modeName(it)) }
        val title = stringResource(R.string.replaygain)
        SettingRow(title, stringResource(R.string.replaygain_about), state = stringResource(modeName(g.mode)), opens = true) {
            open(Picker(title, names, MODES.indexOf(g.mode)) { store(g.copy(mode = MODES[it])) })
        }
        val preamps = PREAMPS.map { stringResource(R.string.preamp_value, signed(it)) }
        val preamp = stringResource(R.string.preamp)
        SettingRow(
            preamp,
            stringResource(R.string.preamp_about),
            state = stringResource(R.string.preamp_value, signed(g.preampDb)),
            opens = true,
        ) {
            open(Picker(preamp, preamps, PREAMPS.indexOf(g.preampDb)) { store(g.copy(preampDb = PREAMPS[it])) })
        }
    }
    val equalizer = remember { equalizerIntent(context) }
    val launch = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {}
    if (equalizer != null) {
        SettingRow(stringResource(R.string.equalizer), stringResource(R.string.equalizer_value), opens = true) {
            // The player's session, so the equalizer applies to it; none before anything has played.
            val session =
                (context.applicationContext as GroovistApplication)
                    .player
                    ?.playerState
                    ?.value
                    ?.audioSessionId
            try {
                launch.launch(Intent(equalizer).apply { session?.let { putExtra(AudioEffect.EXTRA_AUDIO_SESSION, it) } })
            } catch (e: ActivityNotFoundException) {
                Log.w(TAG, "the equalizer is gone", e) // disabled or removed since settings opened
            }
        }
    }
}

/** The accent (BRW-12), from Metro's six, everywhere at once; and album and artist pages
 * taking theirs from the artwork (BRW-13). Both kept. */
@Composable
private fun LookSection(open: (Picker) -> Unit) {
    val accent = currentAccent
    val setAccent = LocalSetAccent.current
    val artwork = LocalArtworkAccent.current
    val setArtwork = LocalSetArtworkAccent.current
    SectionTitle(stringResource(R.string.settings_look))
    val title = stringResource(R.string.accent)
    val names = Accent.entries.map { stringResource(it.label) }
    SettingRow(title, stringResource(R.string.accent_about), state = stringResource(accent.label), opens = true) {
        open(
            Picker(title, names, accent.ordinal) {
                // Stored by the Application, off the main thread.
                setAccent(Accent.entries[it])
            },
        )
    }
    // BRW-13: a tap flips it.
    SettingRow(
        stringResource(R.string.artwork_accent),
        stringResource(R.string.artwork_accent_about),
        state = onOff(artwork),
    ) {
        setArtwork(!artwork)
    }
}

private fun modeName(mode: ReplayGainMode): Int =
    when (mode) {
        ReplayGainMode.OFF -> R.string.replaygain_off
        ReplayGainMode.SMART -> R.string.replaygain_smart
        ReplayGainMode.TRACK -> R.string.replaygain_track
        ReplayGainMode.ALBUM -> R.string.replaygain_album
    }

/** "+3", "-6", "0". */
internal fun signed(db: Int): String = if (db > 0) "+$db" else "$db"

/** The intent that opens the phone's equalizer, or null if it has none. */
private fun equalizerIntent(context: Context): Intent? {
    val intent =
        Intent(AudioEffect.ACTION_DISPLAY_AUDIO_EFFECT_CONTROL_PANEL)
            .putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.packageName)
            .putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_MUSIC)
    return intent.takeIf { it.resolveActivity(context.packageManager) != null }
}

/**
 * The music folders (LIB-1): each picked through the system's folder picker, removed with
 * two taps; then a rescan (LIB-3) with what the scanner is doing.
 */
@Composable
private fun LibrarySection(scanner: Scanner) {
    val state by scanner.state.collectAsState()
    val folders by scanner.folders.collectAsState()
    var removing by remember(LocalSettingsVisit.current) { mutableStateOf<String?>(null) }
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
    val unknownState = stringResource(if (showUnknown) R.string.unknown_shown else R.string.unknown_hidden)
    SettingRow(stringResource(R.string.unknown_files), stringResource(R.string.unknown_about), state = unknownState) {
        removing = null
        scanner.toggleShowUnknown()
    }
    WriteFilesRow(scanner) { removing = null }
}

/**
 * Writing edits to the files (MET-3). Turning it on asks for write access to each folder
 * that lacks it, one at a time, through the folder picker opened on it; it turns on once
 * every folder is writable. A folder not picked again leaves it off, and the row says which.
 */
@Composable
private fun WriteFilesRow(
    scanner: Scanner,
    tapped: () -> Unit,
) {
    val on by scanner.writeFiles.collectAsState()
    // The folder's key: saved, as the activity may be remade while the picker is open.
    var asking by rememberSaveable { mutableStateOf<String?>(null) }
    var refused by remember { mutableStateOf<MusicFolder?>(null) }
    var next by remember { mutableStateOf(false) }
    val grant =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
            val folder =
                scanner.folders.value.firstOrNull { it.docId == asking } ?: return@rememberLauncherForActivityResult
            asking = null
            if (tree != null && scanner.keepWrite(folder, tree)) next = true else refused = folder
        }
    val askNext = {
        val folder = scanner.foldersWithoutWrite().firstOrNull()
        if (folder == null) {
            scanner.setWriteFiles(true)
        } else {
            asking = folder.docId
            // The picker opens on a document, not a tree: the folder itself.
            val tree = folder.treeUri.toUri()
            grant.launch(DocumentsContract.buildDocumentUri(tree.authority, DocumentsContract.getTreeDocumentId(tree)))
        }
    }
    LaunchedEffect(next) {
        if (next) {
            next = false
            askNext()
        }
    }
    val value =
        refused?.let { stringResource(R.string.write_files_grant, folderName(it.docId)) }
            ?: stringResource(R.string.write_files_about)
    SettingRow(stringResource(R.string.write_files), value, state = onOff(on)) {
        tapped()
        refused = null
        if (on) scanner.setWriteFiles(false) else askNext()
    }
}

/**
 * A folder's name for people: its path on its volume ("Music/Rock"), from its key
 * (`authority/documentId`, see [Scanner]).
 */
internal fun folderName(key: String): String {
    val id = key.substringAfter('/')
    return id.substringAfter(':').ifEmpty { id }
}

/**
 * Export and import of the library data (BAK-6): playlists, edits and settings, to and from
 * a file the user picks through the system's file picker. Import replaces them, so it asks
 * for a second tap; then its entries are matched to the library as after a restore.
 */
@Composable
private fun DataRows(
    core: App,
    scanner: Scanner,
    imported: () -> Unit,
) {
    // The app's context, not the activity's: the copy can outlast this screen.
    val context = LocalContext.current.applicationContext
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var confirming by remember(LocalSettingsVisit.current) { mutableStateOf(false) }
    var exported by remember { mutableStateOf<String?>(null) }
    var importedValue by remember { mutableStateOf<String?>(null) }

    /** Runs [work] off the main thread unless an export or import is already running. */
    fun once(work: () -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                withContext(Dispatchers.IO) { work() }
            } finally {
                busy = false
            }
        }
    }
    val save =
        rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(DATA_TYPE)) { uri ->
            if (uri != null) once { exported = exportData(context, core, uri) }
        }
    val open =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri == null) return@rememberLauncherForActivityResult
            once {
                val failure = importData(context, core, uri)
                importedValue = failure ?: context.getString(R.string.data_imported)
                if (failure == null) {
                    // Here, not after: this finishes even if the user leaves settings meanwhile.
                    (context as? GroovistApplication)?.look?.value =
                        Look(
                            accentOf(runCatching { core.setting(ACCENT_KEY) }.getOrNull()),
                            runCatching { core.setting(ARTWORK_ACCENT_KEY) }.getOrNull() == ON,
                        )
                    scanner.imported()
                    scope.launch { imported() }
                }
            }
        }
    SettingRow(stringResource(R.string.data_export), exported ?: stringResource(R.string.data_export_value)) {
        confirming = false
        if (!busy) save.launch(context.getString(R.string.data_file_name, LocalDate.now().toString()))
    }
    val importValue =
        when {
            confirming -> stringResource(R.string.data_import_confirm)
            else -> importedValue ?: stringResource(R.string.data_import_value)
        }
    SettingRow(stringResource(R.string.data_import), importValue) {
        if (!confirming) {
            confirming = true
            return@SettingRow
        }
        confirming = false
        if (!busy) open.launch(arrayOf("*/*"))
    }
}

/** Writes the library data to [uri], just created by the file picker; deleted again on failure. What to show. */
private fun exportData(
    context: Context,
    core: App,
    uri: Uri,
): String {
    val resolver = context.contentResolver
    val temp = File(context.cacheDir, "export.db")
    temp.delete()
    val failure =
        try {
            core.exportUserdata(temp.path)
            // "wt": some providers don't truncate on "w", leaving an older, longer file's tail.
            val out = resolver.openOutputStream(uri, "wt") ?: throw IOException(uri.toString())
            out.use { o -> temp.inputStream().use { it.copyTo(o) } }
            return context.getString(R.string.data_exported)
        } catch (e: AppException) {
            e
        } catch (e: IOException) {
            e
        } catch (e: SecurityException) {
            e
        } catch (e: IllegalArgumentException) {
            e
        } finally {
            temp.delete()
        }
    try {
        DocumentsContract.deleteDocument(resolver, uri)
    } catch (_: Exception) {
        // Best effort: the provider may not allow it.
    }
    return context.getString(R.string.crash_failed, failure.message.orEmpty())
}

/** Replaces the library data with that of the export at [uri]. Null if done, else what went wrong. */
private fun importData(
    context: Context,
    core: App,
    uri: Uri,
): String? {
    // A copy: the import migrates it in place, and SQLite needs a real file. A name of its
    // own, so no journal an earlier import left behind (killed mid-way) applies to it.
    var temp: File? = null
    return try {
        temp = File.createTempFile("import", ".db", context.cacheDir)
        val input = context.contentResolver.openInputStream(uri) ?: throw IOException(uri.toString())
        input.use { i -> temp.outputStream().use { i.copyTo(it) } }
        core.importUserdata(temp.path)
        null
    } catch (_: AppException.NotAnExport) {
        context.getString(R.string.data_not_export)
    } catch (_: AppException.TooNew) {
        context.getString(R.string.data_too_new)
    } catch (e: AppException) {
        context.getString(R.string.crash_failed, e.message.orEmpty())
    } catch (e: IOException) {
        context.getString(R.string.crash_failed, e.message.orEmpty())
    } catch (e: SecurityException) {
        context.getString(R.string.crash_failed, e.message.orEmpty())
    } catch (e: RuntimeException) {
        // A provider failing in its own way (IllegalArgumentException and the like).
        context.getString(R.string.crash_failed, e.message ?: e.javaClass.simpleName)
    } finally {
        temp?.delete()
        temp?.let { File(it.path + "-journal").delete() }
    }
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
    var confirming by remember(LocalSettingsVisit.current) { mutableStateOf(false) }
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

/** Android Auto's package: its section shows only when it's installed (AUT-9). */
private const val ANDROID_AUTO = "com.google.android.projection.gearhead"

/** Android Auto's setup help (AUT-9), when Android Auto is on the phone. */
@Composable
private fun AndroidAutoSection(open: () -> Unit) {
    val context = LocalContext.current
    val installed =
        remember {
            try {
                context.packageManager.getPackageInfo(ANDROID_AUTO, 0)
                true
            } catch (_: PackageManager.NameNotFoundException) {
                false
            }
        }
    if (!installed) return
    Spacer(Modifier.height(Space.sectionGap))
    SectionTitle(stringResource(R.string.settings_android_auto))
    SettingRow(stringResource(R.string.auto_setup), stringResource(R.string.auto_setup_value), opens = true, onClick = open)
}

/**
 * How to let Android Auto show an app that isn't from the Play Store (AUT-9), and a way to
 * its settings, as podist has it.
 */
@Composable
private fun AndroidAutoHelp(dismiss: () -> Unit) {
    val context = LocalContext.current
    FullScreen(dismiss) {
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = Space.margin, vertical = 20.dp),
        ) {
            BasicText(stringResource(R.string.settings_android_auto), style = Type.title)
            Spacer(Modifier.height(Space.rowGap))
            BasicText(stringResource(R.string.auto_help), style = Type.body)
            Spacer(Modifier.height(Space.rowGap))
            Action(stringResource(R.string.auto_open)) { openAndroidAuto(context) }
            Action(stringResource(R.string.action_close), onClick = dismiss)
        }
    }
}

/** Android Auto's own screen if it has one to launch, else its app info (step 1's way). */
private fun openAndroidAuto(context: Context) {
    val intent =
        context.packageManager.getLaunchIntentForPackage(ANDROID_AUTO)
            ?: Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", ANDROID_AUTO, null))
    try {
        context.startActivity(intent)
    } catch (e: ActivityNotFoundException) {
        Log.w(TAG, "android auto is gone", e) // uninstalled since settings opened
    }
}

private const val TAG = "groovist"

private const val CRASH_TYPE = "text/plain"
private const val CRASH_NAME = "groovist-crashes.txt"

/** An export: SQLite, which no other app opens on its own. */
private const val DATA_TYPE = "application/octet-stream"

@Composable
internal fun SectionTitle(text: String) {
    BasicText(text, style = Type.item.copy(color = accent))
}

/** Which visit to settings this is: the two-tap confirmations start over on each. */
private val LocalSettingsVisit = compositionLocalOf { 0 }
