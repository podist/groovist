// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import androidx.core.net.toUri
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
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

/** What the scanner is doing (settings › library shows it). */
sealed interface ScanState {
    data object Idle : ScanState

    data object Listing : ScanState

    data class Reading(
        val done: Int,
        val total: Int,
    ) : ScanState

    /** [unreachable]: folders whose permission is gone (after a restore) or that are missing. */
    data class Done(
        val tracks: ULong,
        val unreachable: List<String>,
    ) : ScanState

    data class Failed(
        val message: String,
    ) : ScanState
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

    @OptIn(ExperimentalCoroutinesApi::class)
    private val io = Dispatchers.IO.limitedParallelism(PARALLEL)

    /** The picked folders, oldest first; empty if the database fails (the scan says so). */
    suspend fun folders(): List<MusicFolder> =
        withContext(Dispatchers.IO) {
            try {
                core.folders()
            } catch (_: AppException) {
                emptyList()
            }
        }

    /** Scans now, unless a scan is running. */
    fun scan() {
        if (!running.tryLock()) return
        scope.launch {
            try {
                mutableState.value = scanAll()
                core.setSetting(LAST_SCAN, System.currentTimeMillis().toString())
            } catch (e: AppException) {
                mutableState.value = ScanState.Failed(e.message.orEmpty())
            } finally {
                running.unlock()
            }
        }
    }

    /**
     * Adds the folder the picker returned, keeps its read permission across restarts, and
     * scans.
     */
    fun addFolder(tree: Uri) {
        scope.launch {
            try {
                context.contentResolver.takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                core.addFolder(MusicFolder(DocumentsContract.getTreeDocumentId(tree), tree.toString()))
            } catch (e: AppException) {
                mutableState.value = ScanState.Failed(e.message.orEmpty())
                return@launch
            } catch (e: SecurityException) {
                mutableState.value = ScanState.Failed(e.message.orEmpty())
                return@launch
            }
            scan()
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
                    mutableState.value = ScanState.Done(core.trackCount(), emptyList())
                } catch (e: AppException) {
                    mutableState.value = ScanState.Failed(e.message.orEmpty())
                }
            }
            try {
                context.contentResolver.releasePersistableUriPermission(
                    folder.treeUri.toUri(),
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            } catch (_: SecurityException) {
                // Already gone.
            }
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
                    val entries = listing.map { (path, f) -> ScanEntry(path, f.size, f.mtimeMs) }
                    Triple(folder, listing, core.planScan(folder.docId, entries))
                }
            }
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
        return ScanState.Done(withContext(Dispatchers.IO) { core.trackCount() }, unreachable)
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
        } catch (_: SecurityException) {
            null
        } catch (_: FileNotFoundException) {
            null
        }
    }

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
            buildList {
                while (c.moveToNext()) {
                    val name = c.getString(1) ?: continue
                    add(
                        Child(
                            id = c.getString(0),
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
                core.scanFile(folder, ScanEntry(path, file.size, file.mtimeMs), pfd.fd)
            }
        } catch (_: FileNotFoundException) {
            // Gone since the listing: the next scan forgets it.
        } catch (_: SecurityException) {
            // The grant went away mid-scan: the next scan reports the folder.
        } catch (_: AppException) {
            // Not stored this time (the database failed): the next scan tries again.
        }
    }

    private companion object {
        const val PARALLEL = 8
        const val DUE_MS = 5 * 60 * 1000L
        const val LAST_SCAN = "last_scan_ms"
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
