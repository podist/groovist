// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.ComponentName
import android.content.Context
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.FileOpener
import io.github.groovist.app.core.PlayerEvents
import io.github.groovist.app.core.PlayerState
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.FileNotFoundException
import java.io.IOException
import java.util.concurrent.CancellationException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutionException

private const val TAG = "groovist"

/** What [DocumentOpener.openForWriting] gives for a file gone from its folder. */
private const val GONE = -2

/**
 * Receives the Rust player's callbacks (on its thread) as flows, which the UI and the
 * playback service collect on the main thread.
 */
class PlayerFlows : PlayerEvents {
    private val state = MutableStateFlow<PlayerState?>(null)

    // Events, not state: the same failure twice must reach collectors twice.
    private val errors =
        MutableSharedFlow<String>(extraBufferCapacity = 16, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** The latest player state; null until Rust reports one. */
    val playerState: StateFlow<PlayerState?> = state.asStateFlow()

    /** Tracks that couldn't play (they're skipped), and audio output failures. */
    val playbackErrors: SharedFlow<String> = errors.asSharedFlow()

    override fun playerState(state: PlayerState) {
        val before = this.state.value
        // For long listening tests: `adb logcat -s groovist` shows each rise.
        if (state.underruns > (before?.underruns ?: 0uL) || state.xruns > (before?.xruns ?: 0uL)) {
            Log.w(TAG, "underruns ${state.underruns}, xruns ${state.xruns}, track ${state.index} at ${state.positionMs} ms")
        }
        this.state.value = state
    }

    override fun playbackError(message: String) {
        Log.w(TAG, "playback: $message")
        errors.tryEmit(message)
    }
}

/**
 * Opens library files for the Rust player and tag writer, which can't: the folder grants
 * are the app's. Called on the player's thread, or the one writing an edit.
 */
class DocumentOpener(
    private val context: Context,
    private val core: App,
) : FileOpener {
    override fun open(
        folder: String,
        docId: String,
    ): Int = open(folder, docId, "r")

    /** Files open for writing, by descriptor: closed here so their provider hears of it. */
    private val writing = ConcurrentHashMap<Int, ParcelFileDescriptor>()

    /**
     * For writing an edit to the file (MET-3): -1 without write access to its folder, -2 if
     * it's gone from a folder that can be reached. The descriptor isn't detached:
     * [finishWriting] closes it, which a provider may need to save the file or tell the
     * media store.
     */
    override fun openForWriting(
        folder: String,
        docId: String,
    ): Int {
        var missing = false
        val pfd = document(folder, docId, "rw") { missing = true }
        return when {
            pfd != null -> pfd.fd.also { writing[it] = pfd }
            missing && reachable(folder) -> GONE
            else -> -1
        }
    }

    /** Whether music folder [folder] itself can be read now: not an unmounted card. */
    private fun reachable(folder: String): Boolean =
        try {
            val tree =
                core
                    .folders()
                    .firstOrNull { it.docId == folder }
                    ?.treeUri
                    ?.toUri()
            tree != null &&
                context.contentResolver
                    .query(
                        DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree)),
                        arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                        null,
                        null,
                        null,
                    )?.use { it.moveToFirst() } == true
        } catch (_: AppException) {
            false
        } catch (_: RuntimeException) {
            false // the provider failed
        }

    override fun finishWriting(fd: Int): Boolean =
        try {
            writing.remove(fd)?.close() != null
        } catch (_: IOException) {
            false // the provider couldn't save it
        }

    private fun open(
        folder: String,
        docId: String,
        mode: String,
    ): Int = document(folder, docId, mode)?.detachFd() ?: -1

    private fun document(
        folder: String,
        docId: String,
        mode: String,
        missing: () -> Unit = {},
    ): ParcelFileDescriptor? {
        val tree =
            try {
                core
                    .folders()
                    .firstOrNull { it.docId == folder }
                    ?.treeUri
                    ?.toUri()
            } catch (_: AppException) {
                null
            } ?: return null
        return try {
            val uri = DocumentsContract.buildDocumentUriUsingTree(tree, docId)
            context.contentResolver.openFileDescriptor(uri, mode)
        } catch (_: FileNotFoundException) {
            missing()
            null // moved or deleted since the scan
        } catch (_: SecurityException) {
            null // the folder's grant is gone
        } catch (_: IllegalArgumentException) {
            missing()
            null // the provider doesn't know the ID: gone, to some providers
        } catch (_: RuntimeException) {
            null // the provider failed (an unmounted card): an exception here would reach Rust
        }
    }
}

/**
 * The app's handle on the playback service: albums play through Media3, so the session
 * (notification, lock screen, Bluetooth) follows. Connected while the activity is started.
 */
class Playback(
    private val context: Context,
) {
    private var controller: ListenableFuture<MediaController>? = null

    fun connect() {
        if (controller != null) return
        val token = SessionToken(context, ComponentName(context, PlaybackService::class.java))
        controller = MediaController.Builder(context, token).buildAsync()
    }

    fun release() {
        controller?.let(MediaController::releaseFuture)
        controller = null
    }

    /** Plays album [album] from track [track] (its first if null). */
    fun play(
        album: Long,
        track: Long?,
    ) = play(PlayRequest.Album(album, track))

    /** Plays what [request] asks for, through the session (so it gets audio focus). */
    fun play(request: PlayRequest) =
        control {
            it.setMediaItem(playItem(request))
            it.prepare()
            it.play()
        }

    /** “Play X” from the Assistant: the session picks what X is and plays it if anything matches (AUT-7). */
    fun playSearch(query: String) = control { it.sendCustomCommand(PLAY_SEARCH, Bundle().apply { putString(ARG_QUERY, query) }) }

    /**
     * Now playing's controls, through the session as the notification's are: play takes
     * audio focus, and the session prepares a restored queue first.
     */
    val controls =
        Controls(
            play = { control { it.play() } },
            pause = { control { it.pause() } },
            seekTo = { ms -> control { it.seekTo(ms) } },
            next = { control { it.seekToNext() } },
            previous = { control { it.seekToPrevious() } },
            nextAlbum = { control { it.sendCustomCommand(NEXT_ALBUM, Bundle.EMPTY) } },
            skipTo = { block, index ->
                control {
                    it.sendCustomCommand(
                        SKIP_TO,
                        Bundle().apply {
                            putLong(ARG_BLOCK, block.toLong())
                            putInt(ARG_INDEX, index.toInt())
                        },
                    )
                }
            },
            scrub = { phase, ms ->
                control {
                    it.sendCustomCommand(
                        SCRUB,
                        Bundle().apply {
                            putInt(ARG_PHASE, phase)
                            putLong(ARG_MS, ms)
                        },
                    )
                }
            },
            removeBlocks = { ids ->
                control {
                    it.sendCustomCommand(
                        REMOVE_BLOCKS,
                        Bundle().apply {
                            putLongArray(
                                ARG_BLOCKS,
                                ids
                                    .map { b ->
                                        b.toLong()
                                    }.toLongArray(),
                            )
                        },
                    )
                }
            },
        )

    /** Runs [action] on the controller once it's connected. */
    private fun control(action: (MediaController) -> Unit) {
        val future = controller ?: return
        future.addListener({
            val c =
                try {
                    future.get()
                } catch (_: ExecutionException) {
                    return@addListener // the service couldn't start (no core)
                } catch (_: CancellationException) {
                    return@addListener // released meanwhile
                }
            action(c)
        }, ContextCompat.getMainExecutor(context))
    }
}

/** What the player views can do. */
class Controls(
    val play: () -> Unit,
    val pause: () -> Unit,
    val seekTo: (Long) -> Unit,
    val next: () -> Unit,
    val previous: () -> Unit,
    val nextAlbum: () -> Unit,
    /** The queue's (QUE-8). */
    val skipTo: (block: ULong, index: UInt) -> Unit,
    val removeBlocks: (List<ULong>) -> Unit,
    /** Fine scrubbing's sound (PLY-12): a phase ([SCRUB_START], [SCRUB_TO], [SCRUB_END]) and the finger's ms. */
    val scrub: (phase: Int, ms: Long) -> Unit = { _, _ -> },
)
