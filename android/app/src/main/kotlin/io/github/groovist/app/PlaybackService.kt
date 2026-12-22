// SPDX-License-Identifier: MIT
@file:OptIn(UnstableApi::class)

package io.github.groovist.app

import android.app.PendingIntent
import android.content.Intent
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture

/**
 * Background playback (PLY-8): a Media3 library service around [RustPlayer]. Media3 runs the
 * notification, lock screen and Bluetooth controls and the foreground state from the
 * player's state. A library service so Android Auto can browse later (M5); nothing to
 * browse yet.
 */
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null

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
                .Builder(this, RustPlayer(this, core, flows), Callback())
                .also { builder -> openApp()?.let(builder::setSessionActivity) }
                .build()
    }

    /** Tapping the notification opens the app. */
    private fun openApp(): PendingIntent? {
        val launch = packageManager.getLaunchIntentForPackage(packageName) ?: return null
        launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(this, 0, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onDestroy() {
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

    private class Callback : MediaLibrarySession.Callback {
        /** An empty library for now: Android Auto's tree comes in M5. */
        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> =
            Futures.immediateFuture(
                LibraryResult.ofItem(
                    MediaItem
                        .Builder()
                        .setMediaId("root")
                        .setMediaMetadata(
                            MediaMetadata
                                .Builder()
                                .setIsBrowsable(true)
                                .setIsPlayable(false)
                                .build(),
                        ).build(),
                    params,
                ),
            )

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> =
            Futures.immediateFuture(LibraryResult.ofItemList(ImmutableList.of(), params))

        /** Our items carry only an id (a [PlayRequest]): Rust resolves them, nothing to add. */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(mediaItems)
    }
}
