// SPDX-License-Identifier: MIT
@file:OptIn(UnstableApi::class)

package io.github.groovist.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AudioEffect
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.SettableFuture
import io.github.groovist.app.core.App
import io.github.groovist.app.core.DeviceKind
import io.github.groovist.app.core.OutputChange
import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import io.github.groovist.app.core.QueueTrack
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException

private val COMMANDS =
    Player.Commands
        .Builder()
        .addAll(
            Player.COMMAND_PLAY_PAUSE,
            Player.COMMAND_PREPARE,
            Player.COMMAND_STOP,
            Player.COMMAND_RELEASE,
            Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
            Player.COMMAND_SEEK_TO_DEFAULT_POSITION,
            Player.COMMAND_SEEK_TO_PREVIOUS,
            Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
            Player.COMMAND_SEEK_TO_NEXT,
            Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
            Player.COMMAND_SEEK_TO_MEDIA_ITEM,
            // One item: a play request (an album, albums, a shuffle). The queue is Rust's.
            Player.COMMAND_SET_MEDIA_ITEM,
            Player.COMMAND_GET_CURRENT_MEDIA_ITEM,
            Player.COMMAND_GET_METADATA,
            Player.COMMAND_GET_TIMELINE,
        ).build()

/** The media item that asks for [request]. */
fun playItem(request: PlayRequest): MediaItem = MediaItem.Builder().setMediaId(request.mediaId()).build()

/**
 * Media3's view of the Rust player (PLY-8). Rust owns playback and the block queue; this
 * class forwards Media3's calls and builds Media3's state from Rust's [PlayerState] pushes,
 * whose queue is a window around the current track (a shuffle can hold the whole library). Each Rust control call returns a command number, and its future
 * completes once a pushed state has handled it: until then Media3 shows the state it
 * expects. Runs on the main looper, where the flows are collected.
 */
class RustPlayer(
    private val context: Context,
    private val core: App,
    flows: PlayerFlows,
) : SimpleBasePlayer(Looper.getMainLooper()) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var rust: PlayerState? = flows.playerState.value

    /** When [rust] arrived (elapsed realtime), to extrapolate its position from. */
    private var rustAt = SystemClock.elapsedRealtime()
    private val waiting = ArrayDeque<Pair<ULong, SettableFuture<Unit>>>()

    /** Media3's prepared flag: false when idle (new or stopped). */
    private var prepared = false
    private var playWhenReady = false
    private var playWhenReadyReason = Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST

    /** Paused by a transient focus loss (a call): resumes when focus comes back. */
    private var suppressed = false

    private val focus = AudioFocus(context, ::onFocusChange)

    /** The audio session the system equalizer was told about (PLY-7). */
    private var effectSession: Int? = null

    /** The current track's album cover, as bytes (the system UI can't read our files). */
    private var artwork: Pair<String, ByteArray>? = null

    /** Headphones unplugged or Bluetooth gone: pause before the music comes out loud (PLY-10). */
    private val noisy =
        object : BroadcastReceiver() {
            override fun onReceive(
                context: Context,
                intent: Intent,
            ) {
                if (playWhenReady) {
                    stopWanting(Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY)
                } else if (scrubbing) {
                    // Paused but scrubbing: its sound mustn't come out loud either.
                    core.scrubEnd(null, 0)
                }
            }
        }

    private val audio = context.getSystemService(AudioManager::class.java)

    /** The pending report of an output change; a newer change replaces it. */
    private var reroute: Job? = null

    /** Outputs that came and went since the last report. */
    private val added = mutableSetOf<Int>()
    private val removed = mutableSetOf<Int>()

    /**
     * An output plugged in or out: Rust reopens a stream left on the wrong device (DET-4,
     * DET-5). Some Android versions move a stream to a new device without telling it, so it
     * would keep the old device's format and name. After a moment, so the route has settled.
     */
    private val outputs =
        object : AudioDeviceCallback() {
            /** Registering reports the devices already there: not a change. */
            private var registered = false

            override fun onAudioDevicesAdded(devices: Array<out AudioDeviceInfo>) {
                if (!registered) {
                    registered = true
                    return
                }
                changed(devices, added)
            }

            override fun onAudioDevicesRemoved(devices: Array<out AudioDeviceInfo>) = changed(devices, removed)

            /** Only outputs that can carry music (not screen recording, calls, car buses). */
            private fun changed(
                devices: Array<out AudioDeviceInfo>,
                into: MutableSet<Int>,
            ) {
                val music = devices.filter { it.isSink && deviceKind(it.type) != DeviceKind.OTHER }
                if (music.isEmpty()) return
                into += music.map { it.id }
                reroute?.cancel()
                reroute =
                    scope.launch {
                        delay(REROUTE_SETTLE_MS)
                        core.outputsChanged(OutputChange(added.toList(), removed.toList(), routed()))
                        added.clear()
                        removed.clear()
                    }
            }
        }

    /** Where Android routes music now, where it says (Android 13 and later). */
    private fun routed(): List<Int>? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return null
        val music =
            AudioAttributes
                .Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build()
        return audio.getAudioDevicesForAttributes(music).map { it.id }.ifEmpty { null }
    }

    init {
        // A protected system broadcast: no export flag needed.
        context.registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        audio.registerAudioDeviceCallback(outputs, Handler(Looper.getMainLooper()))
        scope.launch { flows.playerState.collect { it?.let(::onRustState) } }
    }

    private fun onRustState(state: PlayerState) {
        rust = state
        rustAt = SystemClock.elapsedRealtime()
        updateEffects(state.audioSessionId)
        // A scrub over (Rust ends it on any other request): focus taken for it while paused goes back.
        val started = scrubFocus
        if (started != null && !state.scrubbing && state.lastCommand >= started) {
            scrubFocus = null
            // Not sounding (paused, or stopped): the focus goes back.
            if (!(prepared && playWhenReady)) focus.release()
        }
        // The album ended: nothing sounds until play again (which asks for focus anew). A
        // scrub there keeps the focus it took.
        if (state.state == PlaybackState.ENDED && scrubFocus == null) focus.release()
        // Nothing queued any more (a rescan took it): playback isn't wanted, so what's put in
        // next waits, paused, rather than shown as playing in silence.
        if (state.queue.isEmpty() && playWhenReady) {
            stopWanting(Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM)
        }
        while (waiting.isNotEmpty() && waiting.first().first <= state.lastCommand) {
            waiting.removeFirst().second.set(Unit)
        }
        loadArtwork(state.index?.let { state.queue.getOrNull(it.toInt()) }?.track)
        invalidateState()
    }

    /** Reads an album's cover for the notification, lock screen and car (SYS-1), once; an album without gets its placeholder. */
    private fun loadArtwork(track: QueueTrack?) {
        if (track == null) {
            artwork = null
            return
        }
        val key = artworkKey(track)
        if (artwork?.first == key) return
        artwork = key to ByteArray(0)
        val path = track.coverPath
        scope.launch {
            val bytes =
                try {
                    withContext(Dispatchers.IO) {
                        // No cover: its title, as the app's grid shows it (the car needs an image).
                        if (path == null) placeholderPng(context, track.album) else File(path).readBytes()
                    }
                } catch (_: IOException) {
                    return@launch
                }
            if (artwork?.first == key) {
                artwork = key to bytes
                invalidateState()
            }
        }
    }

    /** What the loaded artwork is of: a cover file, or an album's placeholder. */
    private fun artworkKey(track: QueueTrack): String = track.coverPath ?: "placeholder:${track.albumId}:${track.album}"

    /** Tells system equalizers which session we play on (PLY-7). */
    private fun updateEffects(session: Int?) {
        if (session == effectSession) return
        effectSession?.let { sendEffect(AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION, it) }
        session?.let { sendEffect(AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION, it) }
        effectSession = session
    }

    private fun sendEffect(
        action: String,
        session: Int,
    ) {
        context.sendBroadcast(
            Intent(action)
                .putExtra(AudioEffect.EXTRA_AUDIO_SESSION, session)
                .putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.packageName)
                .putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_MUSIC),
        )
    }

    private fun onFocusChange(change: FocusChange) {
        // Focus lost: a scrub's sound stops with the music.
        // Focus lost while paused and scrubbing: the scrub stops. (Playing, the pause below
        // ends it, after the pause, so nothing held sounds in between.)
        if (change != FocusChange.GAIN && !playWhenReady && scrubbing) core.scrubEnd(null, 0)
        when (change) {
            FocusChange.LOSS -> if (playWhenReady) stopWanting(Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS)
            FocusChange.LOSS_TRANSIENT ->
                if (playWhenReady && !suppressed) {
                    suppressed = true
                    sound()
                    invalidateState()
                }
            FocusChange.GAIN ->
                if (suppressed) {
                    suppressed = false
                    sound()
                    invalidateState()
                }
        }
    }

    /** Playback is no longer wanted, for [reason] (not the user's request). */
    private fun stopWanting(reason: Int) {
        playWhenReady = false
        playWhenReadyReason = reason
        suppressed = false
        sound()
        invalidateState()
    }

    /**
     * Makes Rust sound or not to match Media3's state, with audio focus: playing needs it
     * (denied: playback stops being wanted), a suppressed player keeps it to resume, and a
     * paused one gives it back.
     */
    private fun sound(): ListenableFuture<*> {
        if (prepared && playWhenReady && !suppressed) {
            if (focus.acquire()) return handled(core.play())
            playWhenReady = false
            playWhenReadyReason = Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS
        }
        if (!playWhenReady) focus.release()
        return handled(core.pause())
    }

    /** A future that completes once Rust has handled command [number]. */
    private fun handled(number: ULong): ListenableFuture<Unit> {
        if ((rust?.lastCommand ?: 0uL) >= number) return Futures.immediateFuture(Unit)
        return SettableFuture.create<Unit>().also { waiting.addLast(number to it) }
    }

    private fun done(): ListenableFuture<Unit> = Futures.immediateFuture(Unit)

    override fun getState(): State {
        val builder =
            State
                .Builder()
                .setAvailableCommands(COMMANDS)
                .setPlayWhenReady(playWhenReady, playWhenReadyReason)
                .setPlaybackSuppressionReason(
                    if (suppressed) {
                        Player.PLAYBACK_SUPPRESSION_REASON_TRANSIENT_AUDIO_FOCUS_LOSS
                    } else {
                        Player.PLAYBACK_SUPPRESSION_REASON_NONE
                    },
                )
        val r = rust
        val index = r?.index?.toInt()
        if (r == null || index == null || r.queue.isEmpty()) {
            return builder.setPlaybackState(Player.STATE_IDLE).build()
        }
        val art = artwork?.takeIf { it.second.isNotEmpty() }
        val playlist =
            r.queue.mapIndexed { i, item ->
                val track = item.track
                val durationMs = if (i == index) r.durationMs ?: track.durationMs else track.durationMs
                // The cover loaded is the current track's: on the tracks of its album only.
                val cover = art?.takeIf { it.first == artworkKey(track) }?.second
                // The uid is unique in the queue: a block and a place in it (a track can be
                // queued twice).
                MediaItemData
                    .Builder("${item.block}:${item.index}")
                    .setMediaItem(mediaItem(track, cover))
                    .setDurationUs(durationMs.toLong() * 1000)
                    .setIsSeekable(true)
                    .build()
            }
        val positionMs = r.positionMs?.toLong() ?: 0L
        // Held while scrubbing: the position stands still.
        val advancing = r.state == PlaybackState.PLAYING && playWhenReady && !suppressed && !r.scrubbing
        val position =
            if (advancing) {
                // From when Rust's state arrived, not from now: getState runs at other times too.
                val at = rustAt
                PositionSupplier { positionMs + (SystemClock.elapsedRealtime() - at) }
            } else {
                PositionSupplier.getConstant(positionMs)
            }
        val state =
            when {
                !prepared -> Player.STATE_IDLE
                r.state == PlaybackState.BUFFERING -> Player.STATE_BUFFERING
                r.state == PlaybackState.ENDED -> Player.STATE_ENDED
                else -> Player.STATE_READY
            }
        return builder
            .setPlaylist(playlist)
            .setCurrentMediaItemIndex(index)
            .setContentPositionMs(position)
            .setPlaybackState(state)
            .build()
    }

    override fun handleSetMediaItems(
        mediaItems: List<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ): ListenableFuture<*> {
        val item = mediaItems.getOrNull(if (startIndex == C.INDEX_UNSET) 0 else startIndex)
        val request = item?.let { parsePlayRequest(it.mediaId) } ?: return done()
        val number =
            when (request) {
                is PlayRequest.Album -> core.playAlbum(request.album, request.track)
                is PlayRequest.Albums -> core.playAlbums(request.albums)
                is PlayRequest.Shuffle ->
                    if (request.songs) core.shuffleSongs(request.artist) else core.shuffleAlbums(request.artist)
                is PlayRequest.Playlist -> core.playPlaylist(request.playlist, request.entry)
                is PlayRequest.PlaylistShuffle ->
                    if (request.songs) core.shufflePlaylistSongs(request.playlist) else core.shufflePlaylistAlbums(request.playlist)
                is PlayRequest.Track -> core.playTrack(request.track)
                is PlayRequest.QueueBlock -> core.skipTo(request.block.toULong(), 0u)
                is PlayRequest.Enqueue -> enqueue(request)
            }
        val loading = handled(number)
        // Playing on: the new album sounds too (with focus).
        return if (prepared && playWhenReady) sound() else loading
    }

    private fun enqueue(r: PlayRequest.Enqueue): ULong =
        when {
            r.playlist && r.next -> core.playPlaylistNext(r.id)
            r.playlist -> core.addPlaylistToQueue(r.id)
            r.next -> core.playNext(listOf(r.id))
            else -> core.addToQueue(listOf(r.id))
        }

    override fun handlePrepare(): ListenableFuture<*> {
        prepared = true
        return sound()
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
        this.playWhenReady = playWhenReady
        playWhenReadyReason = Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST
        suppressed = false
        // Idle: nothing may sound; prepare starts playback if it's still wanted.
        if (!prepared) {
            if (!playWhenReady) focus.release()
            return done()
        }
        return sound()
    }

    override fun handleSeek(
        mediaItemIndex: Int,
        positionMs: Long,
        seekCommand: Int,
    ): ListenableFuture<*> {
        val current = rust?.index?.toInt()
        val number =
            when (seekCommand) {
                // Rust decides between the track before and this one's start (3 s).
                Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> core.previousTrack()
                Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> core.nextTrack()
                else -> {
                    val item = rust?.queue?.getOrNull(mediaItemIndex)
                    if (item != null && mediaItemIndex != current) {
                        core.skipTo(item.block, item.index)
                    } else {
                        core.seekTo(if (positionMs == C.TIME_UNSET) 0uL else positionMs.toULong())
                    }
                }
            }
        // After the album's end a seek plays again: with focus, or not at all.
        val seek = handled(number)
        return if (prepared && playWhenReady) sound() else seek
    }

    /**
     * `next album` (QUE-9), from the session's custom command. As a seek: after the end it
     * plays again, with focus, or not at all.
     */
    fun nextAlbum() {
        core.nextAlbum()
        if (prepared && playWhenReady) sound()
    }

    /** The library's `shuffle albums` or `shuffle songs` (AUT-6): as a seek, it plays on with focus. */
    fun shuffle(songs: Boolean) {
        if (songs) core.shuffleSongs(null) else core.shuffleAlbums(null)
        if (prepared && playWhenReady) sound()
    }

    /**
     * The command that started a scrub which took focus (PLY-12), until Rust reports it over:
     * Rust owns the scrub and ends it on any other request, so its state says when.
     */
    private var scrubFocus: ULong? = null

    /** The track the drag started on: its let-go seeks only in that one. */
    private var scrubTrack: Long? = null

    /** A scrub is on, or started and not yet in Rust's state. */
    private val scrubbing get() = scrubFocus != null || rust?.scrubbing == true

    /**
     * Fine scrubbing's sound (PLY-12), from the session: [phase] [SCRUB_START], [SCRUB_TO] or
     * [SCRUB_END], the finger at [ms] ([SCRUB_END]: where playback goes on, or [NO_SEEK]). It
     * needs focus, as play does: without, the scrub is silent.
     */
    fun scrub(
        phase: Int,
        ms: Long,
    ) {
        val at = ms.coerceAtLeast(0).toULong()
        when (phase) {
            SCRUB_START -> {
                scrubTrack =
                    rust?.let { r ->
                        r.index
                            ?.let { r.queue.getOrNull(it.toInt()) }
                            ?.track
                            ?.id
                    }
                if (rust?.queue?.isNotEmpty() == true && focus.acquire()) {
                    scrubFocus = core.scrubStart(at)
                }
            }
            SCRUB_TO -> core.scrubTo(at)
            else -> {
                val track = scrubTrack
                if (ms == NO_SEEK || track == null) {
                    core.scrubEnd(null, 0)
                } else {
                    core.scrubEnd(at, track)
                    // As a seek: after the album's end it plays again, with focus.
                    if (prepared && playWhenReady) sound()
                }
            }
        }
    }

    /** The queue's tap on a track (QUE-8): as a seek, it plays again after the end with focus. */
    fun skipTo(
        block: ULong,
        index: UInt,
    ) {
        core.skipTo(block, index)
        if (prepared && playWhenReady) sound()
    }

    /** The queue's `remove` (QUE-8): the current block going, the next plays, with focus. */
    fun removeBlocks(ids: List<ULong>) {
        core.removeBlocks(ids)
        if (prepared && playWhenReady) sound()
    }

    override fun handleStop(): ListenableFuture<*> {
        prepared = false
        suppressed = false
        focus.release()
        return handled(core.pause())
    }

    override fun handleRelease(): ListenableFuture<*> {
        // The App outlives the service: silence it, stop listening.
        core.pause()
        focus.release()
        updateEffects(null)
        context.unregisterReceiver(noisy)
        audio.unregisterAudioDeviceCallback(outputs)
        scope.cancel()
        waiting.forEach { it.second.set(Unit) }
        waiting.clear()
        return done()
    }
}

/** A queue track as Media3 shows it: titles and the album's cover (SYS-1). */
private fun mediaItem(
    track: QueueTrack,
    cover: ByteArray?,
): MediaItem {
    val metadata =
        MediaMetadata
            .Builder()
            .setTitle(track.title)
            .setArtist(track.artist)
            .setAlbumTitle(track.album)
            .setAlbumArtist(track.albumArtist)
            .setIsPlayable(true)
            .setIsBrowsable(false)
            .also { b -> cover?.let { b.setArtworkData(it, MediaMetadata.PICTURE_TYPE_FRONT_COVER) } }
            .build()
    return MediaItem
        .Builder()
        .setMediaId(PlayRequest.Album(track.albumId, track.id).mediaId())
        .setMediaMetadata(metadata)
        .build()
}

/** How long after an output change the stream reopens: Android's route settles first. */
private const val REROUTE_SETTLE_MS = 500L
