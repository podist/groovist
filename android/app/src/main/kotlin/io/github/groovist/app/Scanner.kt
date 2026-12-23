// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.util.Log
import androidx.core.net.toUri
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.MatchReport
import io.github.groovist.app.core.MusicFolder
import io.github.groovist.app.core.ScanEntry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.FileNotFoundException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/** What the scanner is doing (settings › library shows it). */
sealed interface ScanState {
    data object Idle : ScanState

    data object Listing : ScanState

    data class Reading(
        val done: Int,
        val total: Int,
    ) : ScanState

    /**
     * [unreachable]: folders whose permission is gone (after a restore) or that are missing.
     * [generation] is new each time the library is regrouped, so the lists reload even when
     * nothing else changed (showing the unknown album keeps the track count).
     */
    data class Done(
        val tracks: ULong,
        val unreachable: List<String>,
        val generation: Long,
    ) : ScanState

    data class Failed(
        val message: String,
    ) : ScanState
}

/** What the app asks of the user at launch, before the library (design notes, "First run and restore"). */
enum class Setup {
    /** Folders picked and readable: the library. */
    READY,

    /** No folders yet: pick some. */
    FIRST_RUN,

    /** Folders, none readable: a restored backup (folder grants aren't backed up) to reconnect. */
    RESTORED,
}

/** What happened to the last folder picked, when it wasn't simply added (settings shows it). */
sealed interface FolderNotice {
    /** [folder] is inside [outer], already picked: it wasn't added. Both are folder keys. */
    data class Inside(
        val folder: String,
        val outer: String,
    ) : FolderNotice

    /** [folder] was added and holds [inner], picked before: those were removed. */
    data class Replaced(
        val folder: String,
        val inner: List<String>,
    ) : FolderNotice
}

/**
 * Walks the picked folders through the storage access framework and hands each new or
 * changed audio file to the core (design notes, "Scanning"). Kotlin lists and opens; Rust
 * decides what to read, reads it and stores it. Folders are listed, and files opened, on
 * [PARALLEL] threads: each is a call to the document provider, and one at a time they are
 * several times slower. [scope] runs on a background dispatcher: the core's calls block.
 */
class Scanner(
    private val context: Context,
    private val core: App,
    private val scope: CoroutineScope,
) {
    private val mutableState = MutableStateFlow<ScanState>(ScanState.Idle)
    val state: StateFlow<ScanState> = mutableState
    private val running = Mutex()
    private val generation = AtomicLong()

    /** Set when a scan is asked for while one runs: it runs once more when done. */
    @Volatile private var again = false

    private val mutableNotice = MutableStateFlow<FolderNotice?>(null)

    /** Set when a picked folder overlapped one already picked; cleared by the next pick. */
    val notice: StateFlow<FolderNotice?> = mutableNotice

    private val mutableFolders = MutableStateFlow<List<MusicFolder>>(emptyList())

    /** The picked folders, oldest first; read again after every add, remove and scan. */
    val folders: StateFlow<List<MusicFolder>> = mutableFolders

    private val mutableShowUnknown = MutableStateFlow(false)

    /** Whether files with no album and no artist show, as one unknown album. */
    val showUnknown: StateFlow<Boolean> = mutableShowUnknown

    private val mutableWriteFiles = MutableStateFlow(false)

    /** Whether edits are written to the files too (MET-3). */
    val writeFiles: StateFlow<Boolean> = mutableWriteFiles

    private val mutableSetup = MutableStateFlow<Setup?>(null)

    /** What launch asks for; null until known. */
    val setup: StateFlow<Setup?> = mutableSetup

    private val mutableImports = MutableStateFlow(0)

    /** How many imports have run (BAK-6): what reads a setting once reads it again. */
    val imports: StateFlow<Int> = mutableImports

    private val mutableReport = MutableStateFlow<MatchReport?>(null)

    /** What matching the library to a restored backup found (BAK-5), until dismissed. */
    val report: StateFlow<MatchReport?> = mutableReport

    @OptIn(ExperimentalCoroutinesApi::class)
    private val io = Dispatchers.IO.limitedParallelism(PARALLEL)

    /** One rematch at a time: a scan's end and `done` can both ask. */
    private val rematching = Mutex()

    /**
     * Works out [setup]. A restore is noted in the database, so the rematch runs once the
     * folders are picked again and scanned, even across restarts (BAK-4).
     */
    fun checkSetup() {
        scope.launch {
            mutableSetup.value =
                try {
                    val folders = core.folders()
                    when {
                        folders.isEmpty() -> Setup.FIRST_RUN
                        folders.none { permitted(it) } -> {
                            core.setSetting(REMATCH, REMATCH_PENDING)
                            Setup.RESTORED
                        }
                        else -> Setup.READY
                    }
                } catch (_: AppException) {
                    Setup.READY
                }
        }
    }

    /** Whether the app still holds [folder]'s read grant. */
    fun permitted(folder: MusicFolder): Boolean =
        context.contentResolver.persistedUriPermissions.any { it.uri.toString() == folder.treeUri && it.isReadPermission }

    /**
     * After an import (BAK-6): its playlists and edits are matched to the library as after a
     * restore, once a scan has run; its settings are read again.
     */
    fun imported() {
        mutableImports.value++
        scope.launch {
            try {
                core.setSetting(REMATCH, REMATCH_PENDING)
                mutableShowUnknown.value = core.showUnknown()
                mutableWriteFiles.value = core.writeFiles()
            } catch (_: AppException) {
                // The scan's own failure says more.
            }
            scan()
        }
    }

    fun dismissReport() {
        mutableReport.value = null
    }

    /**
     * The folders screen's `done`: every folder the user means to pick again is picked. The
     * rematch waits for this, so a second folder's tracks aren't reported missing while the
     * first is scanned; if no scan is running it runs now, else at the scan's end.
     */
    fun finishSetup() {
        mutableSetup.value = Setup.READY
        scope.launch { if (!running.isLocked) rematchIfPending(mutableState.value) }
    }

    /** After a restore, once the folders are picked and scanned: the saved references matched to it. */
    private suspend fun rematchIfPending(state: ScanState) {
        if (mutableSetup.value != Setup.READY || state !is ScanState.Done || state.tracks == 0uL) return
        rematching.withLock {
            try {
                if (core.setting(REMATCH) != REMATCH_PENDING) return
                mutableReport.value = core.rematch()
                core.setSetting(REMATCH, REMATCH_DONE)
            } catch (_: AppException) {
                // Tried again after the next scan.
            }
        }
    }

    /** Reads the folder list again; kept as it was if the database fails. */
    fun refreshFolders() {
        scope.launch { reloadFolders() }
    }

    private fun reloadFolders() {
        try {
            mutableFolders.value = core.folders()
            mutableShowUnknown.value = core.showUnknown()
            mutableWriteFiles.value = core.writeFiles()
        } catch (_: AppException) {
            // The scan or the action reports the failure.
        }
    }

    /** The picked folders groovist can't write to: those to ask about before writing (MET-3). */
    fun foldersWithoutWrite(): List<MusicFolder> {
        val writable =
            context.contentResolver.persistedUriPermissions
                .filter { it.isWritePermission }
                .map { it.uri }
                .toSet()
        return mutableFolders.value.filter { it.treeUri.toUri() !in writable }
    }

    /**
     * Keeps write access to [folder], picked again as [tree]; false if the user picked another
     * folder, or the grant can't be kept.
     */
    fun keepWrite(
        folder: MusicFolder,
        tree: Uri,
    ): Boolean =
        try {
            folderKey(tree) == folder.docId &&
                run {
                    context.contentResolver.takePersistableUriPermission(tree, READ_WRITE)
                    true
                }
        } catch (_: RuntimeException) {
            false // no persistable grant, or not a tree URI
        }

    /**
     * Writes edits to the files too, or stops. Turning it off keeps the folders' write
     * access, so edits already written can still be put back (MET-5).
     */
    fun setWriteFiles(on: Boolean) {
        scope.launch {
            try {
                core.setWriteFiles(on)
                mutableWriteFiles.value = core.writeFiles()
            } catch (_: AppException) {
                // The row shows what's stored.
            }
        }
    }

    /** Scans now; if a scan is running, once more after it (it may have missed a change). */
    fun scan() {
        again = true
        if (!running.tryLock()) return
        scope.launch {
            try {
                while (again) {
                    again = false
                    val done = scanAll()
                    mutableState.value = done
                    core.setSetting(LAST_SCAN, System.currentTimeMillis().toString())
                    rematchIfPending(done)
                }
            } catch (e: AppException) {
                mutableState.value = ScanState.Failed(e.message.orEmpty())
            } catch (e: RuntimeException) {
                // A document provider failing in a way not handled below: report it, don't
                // crash the app on every open.
                mutableState.value = ScanState.Failed(e.message ?: e.javaClass.simpleName)
            } finally {
                running.unlock()
                reloadFolders()
            }
            // Asked for between the loop's last check and the unlock.
            if (again) scan()
        }
    }

    /**
     * Adds the folder the picker returned, keeps its read permission across restarts, and
     * scans.
     */
    fun addFolder(tree: Uri) {
        mutableNotice.value = null
        scope.launch {
            val key: String
            val inner: List<MusicFolder>
            try {
                key = folderKey(tree)
                // Folders don't nest: one inside another would read its files twice. The
                // inner one goes, whichever was picked first, and the user is told why.
                val picked = core.folders().filter { it.docId != key }
                picked.firstOrNull { contains(it, tree) }?.let {
                    mutableNotice.value = FolderNotice.Inside(key, it.docId)
                    return@launch
                }
                inner = picked.filter { contains(MusicFolder(key, tree.toString()), it.treeUri.toUri()) }
                // With writing on, a new folder is writable too: the picker granted both.
                val mode = if (core.writeFiles()) READ_WRITE else Intent.FLAG_GRANT_READ_URI_PERMISSION
                context.contentResolver.takePersistableUriPermission(tree, mode)
                core.addFolder(MusicFolder(key, tree.toString()))
            } catch (e: AppException) {
                mutableState.value = ScanState.Failed(e.message.orEmpty())
                return@launch
            } catch (e: RuntimeException) {
                // No persistable grant, or not a tree URI.
                mutableState.value = ScanState.Failed(e.message ?: e.javaClass.simpleName)
                return@launch
            }
            // Added: whatever happens to the inner folders, it's listed and scanned.
            try {
                if (inner.isNotEmpty()) {
                    running.withLock {
                        for (folder in inner) {
                            core.removeFolder(folder.docId)
                            release(folder)
                        }
                        core.regroup()
                    }
                    mutableNotice.value = FolderNotice.Replaced(key, inner.map { it.docId })
                }
            } catch (e: AppException) {
                // An inner folder that couldn't be removed is still listed: the user can
                // remove it by hand.
                mutableState.value = ScanState.Failed(e.message.orEmpty())
            } finally {
                reloadFolders()
                scan()
            }
        }
    }

    /**
     * Removes a folder and its tracks, after any running scan (which could store a track
     * of it again), and gives back its permission.
     */
    fun removeFolder(folder: MusicFolder) {
        scope.launch {
            running.withLock {
                try {
                    core.removeFolder(folder.docId)
                    core.regroup()
                    val unreachable = (mutableState.value as? ScanState.Done)?.unreachable.orEmpty()
                    mutableState.value = ScanState.Done(core.trackCount(), unreachable - folder.docId, generation.incrementAndGet())
                } catch (e: AppException) {
                    mutableState.value = ScanState.Failed(e.message.orEmpty())
                }
                reloadFolders()
            }
            release(folder)
        }
    }

    /**
     * Runs [change], which regroups the library (a tag edit), after any running scan; then
     * the lists reload. Returns what [change] did; null if it failed.
     */
    suspend fun <T> regroup(change: () -> T): T? =
        running.withLock {
            withContext(Dispatchers.IO) {
                try {
                    val result = change()
                    val unreachable = (mutableState.value as? ScanState.Done)?.unreachable.orEmpty()
                    mutableState.value = ScanState.Done(core.trackCount(), unreachable, generation.incrementAndGet())
                    result
                } catch (_: AppException) {
                    null
                }
            }
        }

    /**
     * Shows the unknown album if hidden, hides it if shown; after any running scan, then the
     * lists reload. Flipped from what's stored, under the lock, so quick taps alternate, and
     * the row shows what's stored, even after a failure.
     */
    fun toggleShowUnknown() {
        scope.launch {
            running.withLock {
                try {
                    core.setShowUnknown(!core.showUnknown())
                    val unreachable = (mutableState.value as? ScanState.Done)?.unreachable.orEmpty()
                    mutableState.value = ScanState.Done(core.trackCount(), unreachable, generation.incrementAndGet())
                } catch (e: AppException) {
                    mutableState.value = ScanState.Failed(e.message.orEmpty())
                }
                try {
                    mutableShowUnknown.value = core.showUnknown()
                } catch (_: AppException) {
                    // Kept as it was: the failure is reported above.
                }
            }
        }
    }

    /** Gives back a removed folder's permissions: read, and write if it was given. */
    private fun release(folder: MusicFolder) {
        try {
            val uri = folder.treeUri.toUri()
            val write =
                context.contentResolver.persistedUriPermissions.any { it.uri == uri && it.isWritePermission }
            context.contentResolver.releasePersistableUriPermission(
                uri,
                if (write) READ_WRITE else Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        } catch (_: RuntimeException) {
            // Already gone.
        }
    }

    /**
     * Whether the tree [inside] lies within [outer], asked of [outer]'s document provider.
     * A provider that can't say (or another provider) counts as not containing it.
     */
    private fun contains(
        outer: MusicFolder,
        inside: Uri,
    ): Boolean {
        val outerTree = outer.treeUri.toUri()
        if (outerTree.authority != inside.authority) return false
        return try {
            DocumentsContract.isChildDocument(
                context.contentResolver,
                DocumentsContract.buildDocumentUriUsingTree(outerTree, DocumentsContract.getTreeDocumentId(outerTree)),
                DocumentsContract.buildDocumentUriUsingTree(outerTree, DocumentsContract.getTreeDocumentId(inside)),
            )
        } catch (_: RuntimeException) {
            false
        } catch (_: java.io.FileNotFoundException) {
            false
        }
    }

    /** Scans if the last scan was more than five minutes ago (LIB-3). */
    fun scanIfDue() {
        scope.launch {
            val last =
                try {
                    core.setting(LAST_SCAN)?.toLongOrNull() ?: 0
                } catch (_: AppException) {
                    0
                }
            if (System.currentTimeMillis() - last >= DUE_MS) scan()
        }
    }

    private suspend fun scanAll(): ScanState {
        // Each phase's time goes to logcat, to check the scan targets (PRF-1).
        var mark = SystemClock.elapsedRealtime()

        fun phase(what: String) {
            val now = SystemClock.elapsedRealtime()
            Log.i(TAG, "scan: $what in ${now - mark} ms")
            mark = now
        }
        mutableState.value = ScanState.Listing
        val folders = withContext(Dispatchers.IO) { core.folders() }
        val unreachable = mutableListOf<String>()
        val work = mutableListOf<Pair<MusicFolder, Map<String, Listed>>>()
        for (folder in folders) {
            val listing = list(folder.treeUri.toUri())
            if (listing == null) {
                // Not forgotten: it may come back (a re-pick after a restore, an SD card).
                unreachable += folder.docId
                continue
            }
            work += folder to listing
        }
        val plans =
            withContext(Dispatchers.IO) {
                work.map { (folder, listing) ->
                    val entries = listing.map { (path, f) -> ScanEntry(path, f.size, f.mtimeMs, f.docId) }
                    Triple(folder, listing, core.planScan(folder.docId, entries))
                }
            }
        phase("listed ${work.sumOf { it.second.size }} files and planned")
        val total = plans.sumOf { it.third.size }
        val done = AtomicInteger()
        mutableState.value = ScanState.Reading(0, total)
        coroutineScope {
            plans
                .flatMap { (folder, listing, paths) ->
                    val tree = folder.treeUri.toUri()
                    paths.mapNotNull { path -> listing[path]?.let { f -> Triple(folder, tree, path to f) } }
                }.map { (folder, tree, file) ->
                    async(io) {
                        read(folder.docId, tree, file.first, file.second)
                        mutableState.value = ScanState.Reading(done.incrementAndGet(), total)
                    }
                }.awaitAll()
        }
        phase("read $total files")
        withContext(Dispatchers.IO) { core.regroup() }
        phase("grouped")
        // Albums still without a cover may use an image the scan only noted: read those, then
        // group again so they get it.
        val wanted = withContext(Dispatchers.IO) { core.wantedArt() }
        if (wanted.isNotEmpty()) {
            val byFolder = plans.associate { (folder, listing, _) -> folder.docId to (folder.treeUri.toUri() to listing) }
            coroutineScope {
                wanted
                    .mapNotNull { w ->
                        byFolder[w.folder]?.let { (tree, listing) -> listing[w.relPath]?.let { Triple(w, tree, it) } }
                    }.map { (w, tree, file) -> async(io) { read(w.folder, tree, w.relPath, file) } }
                    .awaitAll()
            }
            withContext(Dispatchers.IO) { core.regroup() }
            phase("read ${wanted.size} images and grouped again")
        }
        return withContext(Dispatchers.IO) { ScanState.Done(core.trackCount(), unreachable, generation.incrementAndGet()) }
    }

    /** A file in a listing: its document ID, to open it, and what decides a reread. */
    private class Listed(
        val docId: String,
        val size: ULong,
        val mtimeMs: Long,
    )

    /**
     * Every file under [tree], by its path below the tree, or null if the tree can't be
     * opened. Directories are listed [PARALLEL] at a time.
     */
    private suspend fun list(tree: Uri): Map<String, Listed>? {
        val out = ConcurrentHashMap<String, Listed>()
        val root =
            try {
                DocumentsContract.getTreeDocumentId(tree)
            } catch (_: IllegalArgumentException) {
                return null
            }
        return try {
            coroutineScope {
                fun walk(
                    docId: String,
                    prefix: String,
                ) {
                    launch(io) {
                        for (child in children(tree, docId)) {
                            val path = prefix + child.name
                            if (child.dir) walk(child.id, "$path/") else out[path] = Listed(child.id, child.size, child.mtimeMs)
                        }
                    }
                }
                walk(root, "")
            }
            out
        } catch (_: FileNotFoundException) {
            null
        } catch (_: RuntimeException) {
            // Permission gone (SecurityException), a provider failing, or a listing it
            // hasn't finished (Incomplete): this scan leaves the folder's tracks as they are.
            null
        }
    }

    /** A directory listing the provider marked as still loading, or as failed. */
    private class Incomplete(
        uri: Uri,
    ) : RuntimeException(uri.toString())

    private class Child(
        val id: String,
        val name: String,
        val dir: Boolean,
        val size: ULong,
        val mtimeMs: Long,
    )

    /** One directory's children: one query to the document provider. */
    private fun children(
        tree: Uri,
        docId: String,
    ): List<Child> {
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId)
        val cursor = context.contentResolver.query(uri, COLUMNS, null, null, null) ?: throw FileNotFoundException(uri.toString())
        return cursor.use { c ->
            // A partial listing would make the core forget every file not yet in it.
            val extras = c.extras
            if (extras.getBoolean(DocumentsContract.EXTRA_LOADING) || extras.containsKey(DocumentsContract.EXTRA_ERROR)) {
                throw Incomplete(uri)
            }
            buildList {
                while (c.moveToNext()) {
                    val id = c.getString(0) ?: continue
                    val name = c.getString(1) ?: continue
                    add(
                        Child(
                            id = id,
                            name = name,
                            dir = c.getString(2) == Document.MIME_TYPE_DIR,
                            size = if (c.isNull(3)) 0uL else c.getLong(3).toULong(),
                            mtimeMs = if (c.isNull(4)) 0 else c.getLong(4),
                        ),
                    )
                }
            }
        }
    }

    /** Opens one file and hands it to the core, which reads and stores it. */
    private fun read(
        folder: String,
        tree: Uri,
        path: String,
        file: Listed,
    ) {
        val uri = DocumentsContract.buildDocumentUriUsingTree(tree, file.docId)
        try {
            context.contentResolver.openFileDescriptor(uri, "r")?.use { pfd ->
                core.scanFile(folder, ScanEntry(path, file.size, file.mtimeMs, file.docId), pfd.fd)
            }
        } catch (_: FileNotFoundException) {
            // Gone since the listing: the next scan forgets it.
        } catch (_: AppException) {
            // Not stored this time (an I/O error, or the database failed): what was there
            // stays, and the next scan tries again.
        } catch (_: RuntimeException) {
            // The grant went away mid-scan, or the provider failed: the next scan tries again.
        }
    }

    private companion object {
        private const val READ_WRITE =
            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

        /**
         * A folder's key: the provider's authority and the tree's document ID
         * (`com.android.externalstorage.documents/primary:Music`). Both survive a restore,
         * unlike the URI's grant; the authority keeps two providers' IDs apart.
         */
        fun folderKey(tree: Uri): String = "${tree.authority}/${DocumentsContract.getTreeDocumentId(tree)}"

        const val TAG = "groovist"
        const val PARALLEL = 8
        const val DUE_MS = 5 * 60 * 1000L
        const val LAST_SCAN = "last_scan_ms"

        /** A restore to rematch once scanned; done after. */
        const val REMATCH = "rematch"
        const val REMATCH_PENDING = "pending"
        const val REMATCH_DONE = "done"
        val COLUMNS =
            arrayOf(
                Document.COLUMN_DOCUMENT_ID,
                Document.COLUMN_DISPLAY_NAME,
                Document.COLUMN_MIME_TYPE,
                Document.COLUMN_SIZE,
                Document.COLUMN_LAST_MODIFIED,
            )
    }
}
