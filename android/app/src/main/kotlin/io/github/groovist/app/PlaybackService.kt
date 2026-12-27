// SPDX-License-Identifier: MIT
@file:OptIn(UnstableApi::class)

package io.github.groovist.app

import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.CommandButton
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.SettableFuture
import io.github.groovist.app.core.App
import io.github.groovist.app.core.VoicePick
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Background playback (PLY-8): a Media3 library service around [RustPlayer]. Media3 runs the
 * notification, lock screen and Bluetooth controls and the foreground state from the
 * player's state. A library service, so Android Auto browses the library ([BrowseTree], AUT-1).
 */
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null

    /** Browse requests, off the main thread: the library reads block. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    override fun onCreate() {
        super.onCreate()
        val app = application as GroovistApplication
        val core = app.core
        val flows = app.player
        if (core == null || flows == null) {
            // Nothing to play with; the app shows why.
            stopSelf()
            return
        }
        setMediaNotificationProvider(Notification(this))
        session =
            MediaLibrarySession
                .Builder(this, RustPlayer(this, core, flows), Callback(this, core))
                // `next album` beside next, in the notification and on the lock screen (SYS-1,
                // QUE-9); the car adds the shuffles (Callback.onConnect, AUT-6).
                .setMediaButtonPreferences(ImmutableList.of(nextAlbumButton()))
                .also { builder -> openApp()?.let(builder::setSessionActivity) }
                .build()
        pushChanges(flows, app.scanner)
    }

    /**
     * Tells the car when its lists change: the queue as it moves, the library after a scan.
     * Android Auto keeps the lists it has shown until told.
     */
    private fun pushChanges(
        flows: PlayerFlows,
        scanner: Scanner?,
    ) {
        scope.launch(Dispatchers.Main) {
            flows.playerState.map { it?.queueVersion }.distinctUntilChanged().drop(1).collect {
                session?.notifyChildrenChanged(QUEUE_ID, Int.MAX_VALUE, null)
            }
        }
        scanner ?: return
        scope.launch(Dispatchers.Main) {
            scanner.state.filterIsInstance<ScanState.Done>().map { it.generation }.distinctUntilChanged().drop(1).collect {
                session?.run {
                    for (id in listOf(ALBUMS_ID, ARTISTS_ID, PLAYLISTS_ID, QUEUE_ID)) notifyChildrenChanged(id, Int.MAX_VALUE, null)
                }
            }
        }
    }

    /** The car's playback screen: `next album` and the library's shuffles (AUT-6). */
    fun carButtons(): ImmutableList<CommandButton> =
        ImmutableList.of(
            nextAlbumButton(),
            shuffleButton(SHUFFLE_ALBUMS, R.string.shuffle_albums),
            shuffleButton(SHUFFLE_SONGS, R.string.shuffle_songs),
        )

    private fun nextAlbumButton(): CommandButton =
        CommandButton
            .Builder(CommandButton.ICON_ALBUM)
            .setDisplayName(getString(R.string.action_next_album))
            .setSessionCommand(NEXT_ALBUM)
            .setSlots(CommandButton.SLOT_FORWARD_SECONDARY, CommandButton.SLOT_OVERFLOW)
            .build()

    private fun shuffleButton(
        command: SessionCommand,
        label: Int,
    ): CommandButton =
        CommandButton
            .Builder(CommandButton.ICON_SHUFFLE_ON)
            .setDisplayName(getString(label))
            .setSessionCommand(command)
            .setSlots(CommandButton.SLOT_OVERFLOW)
            .build()

    /** Tapping the notification opens the app. */
    private fun openApp(): PendingIntent? {
        val launch = packageManager.getLaunchIntentForPackage(packageName) ?: return null
        launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(this, 0, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onDestroy() {
        scope.cancel()
        session?.run {
            player.release()
            release()
        }
        session = null
        super.onDestroy()
    }

    /** The notification: the track, then “album · artist” (SYS-1). */
    private class Notification(
        service: PlaybackService,
    ) : DefaultMediaNotificationProvider(
            service,
            { DEFAULT_NOTIFICATION_ID },
            DEFAULT_CHANNEL_ID,
            R.string.playback_channel,
        ) {
        init {
            setSmallIcon(R.drawable.ic_notification)
        }

        override fun getNotificationContentText(metadata: MediaMetadata): CharSequence? =
            listOfNotNull(metadata.albumTitle, metadata.artist)
                .filter { it.isNotEmpty() }
                .joinToString(" · ")
                .ifEmpty { null }
    }

    private class Callback(
        private val service: PlaybackService,
        private val core: App,
    ) : MediaLibrarySession.Callback {
        private val tree =
            BrowseTree(
                core.browseSource(),
                service.packageName,
                { id, n -> service.resources.getQuantityString(id, n, n) },
                { id, args -> service.getString(id, *args) },
            )

        /**
         * Who may do what. The app itself (and its notification): everything, the queue's own
         * commands included. The car and trusted system controllers (lock screen, Bluetooth):
         * browsing, playing, `next album` and the shuffles. Any other app: play, pause and
         * skip, but not reading the library or changing the queue.
         */
        override fun onConnect(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ): MediaSession.ConnectionResult {
            val own = controller.packageName == service.packageName || session.isMediaNotificationController(controller)
            val car = session.isAutoCompanionController(controller) || session.isAutomotiveController(controller)
            val player = MediaSession.ConnectionResult.DEFAULT_PLAYER_COMMANDS
            if (!own && !car && !controller.isTrusted) {
                val limited =
                    player
                        .buildUpon()
                        .removeAll(Player.COMMAND_SET_MEDIA_ITEM, Player.COMMAND_CHANGE_MEDIA_ITEMS)
                        .build()
                return MediaSession.ConnectionResult.accept(
                    MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS
                        .buildUpon()
                        .add(NEXT_ALBUM)
                        .build(),
                    limited,
                )
            }
            val commands =
                MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS
                    .buildUpon()
                    .add(NEXT_ALBUM)
                    .add(SHUFFLE_ALBUMS)
                    .add(SHUFFLE_SONGS)
            if (own) {
                commands
                    .add(SKIP_TO)
                    .add(REMOVE_BLOCKS)
                    .add(PLAY_SEARCH)
                    .add(SCRUB)
            }
            val result =
                MediaSession.ConnectionResult
                    .AcceptedResultBuilder(session)
                    .setAvailableSessionCommands(commands.build())
                    .setAvailablePlayerCommands(player)
            if (car) result.setMediaButtonPreferences(service.carButtons())
            return result.build()
        }

        /**
         * The app's own controller gone (the screen closed or rotated mid-drag): a scrub it
         * started can't be let go by it any more, so it ends here.
         */
        override fun onDisconnected(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ) {
            if (controller.packageName == service.packageName) (session.player as? RustPlayer)?.scrub(SCRUB_END, NO_SEEK)
        }

        override fun onCustomCommand(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            customCommand: SessionCommand,
            args: Bundle,
        ): ListenableFuture<SessionResult> {
            val player = session.player as? RustPlayer
            when (customCommand.customAction) {
                NEXT_ALBUM.customAction -> player?.nextAlbum()
                // The car's shuffles are the library's (AUT-6).
                SHUFFLE_ALBUMS.customAction -> player?.shuffle(songs = false)
                SHUFFLE_SONGS.customAction -> player?.shuffle(songs = true)
                SKIP_TO.customAction -> player?.skipTo(args.getLong(ARG_BLOCK).toULong(), args.getInt(ARG_INDEX).toUInt())
                PLAY_SEARCH.customAction -> return playSearch(session, args.getString(ARG_QUERY).orEmpty())
                SCRUB.customAction -> player?.scrub(args.getInt(ARG_PHASE), args.getLong(ARG_MS))
                REMOVE_BLOCKS.customAction ->
                    player?.removeBlocks(args.getLongArray(ARG_BLOCKS)?.map { it.toULong() }.orEmpty())
                else -> return Futures.immediateFuture(SessionResult(SessionError.ERROR_NOT_SUPPORTED))
            }
            return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
        }

        /** The root; Media3 tells the car search works, the session offering it (AUT-7). */
        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> = Futures.immediateFuture(LibraryResult.ofItem(tree.root(), params))

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> =
            answer {
                val all = tree.children(parentId) ?: return@answer LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)
                val shown = pageOf(all, page, pageSize)
                grantArtwork(browser, shown)
                LibraryResult.ofItemList(shown, params)
            }

        /**
         * The car's search (AUT-7): the matches counted for the browser, which then asks for
         * them page by page. Always counted, 0 if the search fails, or the car's search screen
         * waits forever.
         */
        override fun onSearch(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> =
            answer {
                val count = runCatching { tree.search(query).size }.getOrDefault(0)
                // Session calls on the main thread, as Media3 asks.
                withContext(Dispatchers.Main) { session.notifySearchResultChanged(browser, query, count, params) }
                LibraryResult.ofVoid()
            }

        override fun onGetSearchResult(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> =
            answer {
                val shown = pageOf(runCatching { tree.search(query) }.getOrDefault(emptyList()), page, pageSize)
                grantArtwork(browser, shown)
                LibraryResult.ofItemList(shown, params)
            }

        /** An item asked for by id alone, rebuilt from the library (AUT-8). */
        override fun onGetItem(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> =
            answer {
                val item = tree.item(mediaId) ?: return@answer LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)
                grantArtwork(browser, listOf(item))
                LibraryResult.ofItem(item, null)
            }

        /** The browser asking may read these items' artwork, and only it. */
        private fun grantArtwork(
            browser: MediaSession.ControllerInfo,
            items: List<MediaItem>,
        ) {
            for (item in items) {
                val uri = item.mediaMetadata.artworkUri ?: continue
                try {
                    service.grantUriPermission(browser.packageName, uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                } catch (_: SecurityException) {
                    // Not a package this app can grant to: it shows no artwork.
                }
            }
        }

        /** Answers a browse request from the library, off the main thread. */
        private fun <T : Any> answer(block: suspend () -> LibraryResult<T>): ListenableFuture<LibraryResult<T>> {
            val result = SettableFuture.create<LibraryResult<T>>()
            val job =
                service.scope.launch {
                    result.set(
                        try {
                            block()
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            // Rust's errors and UniFFI's: a browser never crashes the app.
                            LibraryResult.ofError(SessionError.ERROR_UNKNOWN)
                        },
                    )
                }
            // Media3 must get an answer: also if the service goes away first.
            job.invokeOnCompletion { if (!result.isDone) result.set(LibraryResult.ofError(SessionError.ERROR_UNKNOWN)) }
            return result
        }

        /**
         * Our items carry only an id (a [PlayRequest]): Rust resolves them. A voice request
         * (“play X on groovist”) comes as a search: [voice] picks what to play.
         */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> {
            val query =
                mediaItems
                    .singleOrNull()
                    ?.requestMetadata
                    ?.searchQuery ?: return Futures.immediateFuture(mediaItems)
            val result = SettableFuture.create<MutableList<MediaItem>>()
            val job =
                service.scope.launch {
                    val request = runCatching { voice(query) }.getOrNull()
                    if (request == null) {
                        result.setException(UnsupportedOperationException("nothing matches"))
                    } else {
                        result.set(mutableListOf(playItem(request)))
                    }
                }
            job.invokeOnCompletion { cause ->
                if (!result.isDone) result.setException(cause ?: UnsupportedOperationException("no answer"))
            }
            return result
        }

        /**
         * The Assistant's “play X” through the app (AUT-7): plays only if something matches,
         * so a failed search never resumes what was queued.
         */
        private fun playSearch(
            session: MediaSession,
            query: String,
        ): ListenableFuture<SessionResult> {
            val result = SettableFuture.create<SessionResult>()
            val job =
                service.scope.launch {
                    val request = runCatching { voice(query) }.getOrNull()
                    withContext(Dispatchers.Main) {
                        if (request == null) {
                            result.set(SessionResult(SessionError.ERROR_BAD_VALUE))
                        } else {
                            session.player.run {
                                setMediaItem(playItem(request))
                                prepare()
                                play()
                            }
                            result.set(SessionResult(SessionResult.RESULT_SUCCESS))
                        }
                    }
                }
            job.invokeOnCompletion { if (!result.isDone) result.set(SessionResult(SessionError.ERROR_UNKNOWN)) }
            return result
        }

        /** What “play X” plays, as Rust picks it (AUT-7); null if nothing matches. */
        private fun voice(query: String): PlayRequest? =
            when (val pick = core.voice(query)) {
                null -> null
                VoicePick.Library -> PlayRequest.Shuffle(songs = false, artist = null)
                is VoicePick.Album -> PlayRequest.Album(pick.id, null)
                is VoicePick.Artist -> PlayRequest.Shuffle(songs = false, artist = pick.id)
                is VoicePick.Track -> PlayRequest.Album(pick.album, pick.track)
            }
    }
}

/** Skips to the start of the next block (QUE-9): the notification's button and now playing's menu. */
internal val NEXT_ALBUM = SessionCommand("io.github.groovist.NEXT_ALBUM", Bundle.EMPTY)

/** `shuffle albums` and `shuffle songs` of the library: the car's playback screen (AUT-6). */
internal val SHUFFLE_ALBUMS = SessionCommand("io.github.groovist.SHUFFLE_ALBUMS", Bundle.EMPTY)
internal val SHUFFLE_SONGS = SessionCommand("io.github.groovist.SHUFFLE_SONGS", Bundle.EMPTY)

/** The Assistant's “play X” ([ARG_QUERY]), sent by the app (AUT-7). */
internal val PLAY_SEARCH = SessionCommand("io.github.groovist.PLAY_SEARCH", Bundle.EMPTY)
internal const val ARG_QUERY = "query"

/** The queue's tap on a track: [ARG_BLOCK]'s track [ARG_INDEX] (QUE-8). */
internal val SKIP_TO = SessionCommand("io.github.groovist.SKIP_TO", Bundle.EMPTY)

/** The queue's `remove`: blocks [ARG_BLOCKS] (QUE-8). */
internal val REMOVE_BLOCKS = SessionCommand("io.github.groovist.REMOVE_BLOCKS", Bundle.EMPTY)

/**
 * Fine scrubbing's sound (PLY-12), now playing's: [ARG_PHASE] [SCRUB_START], [SCRUB_TO] or
 * [SCRUB_END], the finger at [ARG_MS] ([SCRUB_END]'s: where playback goes on, or [NO_SEEK]).
 * One path for all three, so they arrive in order; the player takes focus for it.
 */
internal val SCRUB = SessionCommand("io.github.groovist.SCRUB", Bundle.EMPTY)
internal const val ARG_PHASE = "phase"
internal const val ARG_MS = "ms"
internal const val SCRUB_START = 0
internal const val SCRUB_TO = 1
internal const val SCRUB_END = 2

/** [SCRUB_END]'s ms for a scrub let go where playback was held (a cancelled drag). */
internal const val NO_SEEK = -1L

internal const val ARG_BLOCK = "block"
internal const val ARG_INDEX = "index"
internal const val ARG_BLOCKS = "blocks"
