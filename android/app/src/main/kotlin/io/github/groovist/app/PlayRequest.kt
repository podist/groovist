// SPDX-License-Identifier: MIT
package io.github.groovist.app

// Pure media id mapping, apart from RustPlayer so JVM tests can load it.

/** What the app asks Media3 to play: Rust builds the queue from it. */
sealed interface PlayRequest {
    /** Album [album] from track [track] (its first if null), replacing the current block (QUE-1). */
    data class Album(
        val album: Long,
        val track: Long?,
    ) : PlayRequest

    /** Albums [albums], one block each, replacing the current block (a selection, QUE-1). */
    data class Albums(
        val albums: List<Long>,
    ) : PlayRequest

    /** `shuffle songs` or `shuffle albums` of artist [artist]'s, or the library (null): QUE-5, QUE-6. */
    data class Shuffle(
        val songs: Boolean,
        val artist: Long?,
    ) : PlayRequest

    /** Playlist [playlist] from its entry [entry] (its start if null), replacing the current block (QUE-4). */
    data class Playlist(
        val playlist: Long,
        val entry: Long?,
    ) : PlayRequest

    /** Song [track] alone (from search), replacing the current block. */
    data class Track(
        val track: Long,
    ) : PlayRequest

    /** The queue's block [block] (the car's queue tab): playback skips to its start. */
    data class QueueBlock(
        val block: Long,
    ) : PlayRequest

    /**
     * `play next` ([next]) or `add to queue` of album or playlist [id] ([playlist]), from the
     * car (QUE-2, QUE-3): what plays now goes on.
     */
    data class Enqueue(
        val id: Long,
        val playlist: Boolean,
        val next: Boolean,
    ) : PlayRequest

    /** `shuffle songs` or `shuffle albums` of playlist [playlist] (QUE-5, QUE-6). */
    data class PlaylistShuffle(
        val songs: Boolean,
        val playlist: Long,
    ) : PlayRequest
}

/**
 * Media ids: `track:<album>:<track>`, `albums:<id>,<id>…`, `shuffle:<songs|albums>:<artist>`,
 * `playlist:<id>:<entry>`, `playlist-shuffle:<songs|albums>:<id>`, `song:<id>`, `queue:<block>`,
 * `enqueue:<next|end>:<album|playlist>:<id>`.
 */
private const val TRACK_PREFIX = "track:"
private const val ALBUMS_PREFIX = "albums:"
private const val SHUFFLE_PREFIX = "shuffle:"
private const val PLAYLIST_PREFIX = "playlist:"
private const val PLAYLIST_SHUFFLE_PREFIX = "playlist-shuffle:"
private const val SONG_PREFIX = "song:"
private const val QUEUE_PREFIX = "queue:"
private const val ENQUEUE_PREFIX = "enqueue:"
private const val SONGS = "songs"
private const val ALBUMS = "albums"

/** The media id that asks for this. */
internal fun PlayRequest.mediaId(): String =
    when (this) {
        is PlayRequest.Album -> "$TRACK_PREFIX$album:${track ?: ""}"
        is PlayRequest.Albums -> ALBUMS_PREFIX + albums.joinToString(",")
        is PlayRequest.Shuffle -> "$SHUFFLE_PREFIX${if (songs) SONGS else ALBUMS}:${artist ?: ""}"
        is PlayRequest.Playlist -> "$PLAYLIST_PREFIX$playlist:${entry ?: ""}"
        is PlayRequest.PlaylistShuffle -> "$PLAYLIST_SHUFFLE_PREFIX${if (songs) SONGS else ALBUMS}:$playlist"
        is PlayRequest.Track -> "$SONG_PREFIX$track"
        is PlayRequest.QueueBlock -> "$QUEUE_PREFIX$block"
        is PlayRequest.Enqueue -> "$ENQUEUE_PREFIX${if (next) "next" else "end"}:${if (playlist) "playlist" else "album"}:$id"
    }

/** What a media id asks for; null if it isn't one of ours. */
internal fun parsePlayRequest(mediaId: String): PlayRequest? =
    when {
        mediaId.startsWith(TRACK_PREFIX) -> {
            val parts = mediaId.removePrefix(TRACK_PREFIX).split(':')
            val album = parts.takeIf { it.size == 2 }?.get(0)?.toLongOrNull()
            val track = parts.getOrNull(1)?.let { if (it.isEmpty()) null else it.toLongOrNull() ?: return null }
            album?.let { PlayRequest.Album(it, track) }
        }
        mediaId.startsWith(ALBUMS_PREFIX) -> {
            val ids = mediaId.removePrefix(ALBUMS_PREFIX).split(',').map { it.toLongOrNull() ?: return null }
            PlayRequest.Albums(ids)
        }
        mediaId.startsWith(SHUFFLE_PREFIX) -> {
            val parts = mediaId.removePrefix(SHUFFLE_PREFIX).split(':')
            val songs =
                when (parts.getOrNull(0)) {
                    SONGS -> true
                    ALBUMS -> false
                    else -> return null
                }
            val artist = parts.takeIf { it.size == 2 }?.get(1) ?: return null
            PlayRequest.Shuffle(songs, if (artist.isEmpty()) null else artist.toLongOrNull() ?: return null)
        }
        // Before `playlist:`, which it starts like.
        mediaId.startsWith(PLAYLIST_SHUFFLE_PREFIX) -> {
            val parts = mediaId.removePrefix(PLAYLIST_SHUFFLE_PREFIX).split(':')
            val songs =
                when (parts.getOrNull(0)) {
                    SONGS -> true
                    ALBUMS -> false
                    else -> return null
                }
            val playlist = parts.takeIf { it.size == 2 }?.get(1)?.toLongOrNull() ?: return null
            PlayRequest.PlaylistShuffle(songs, playlist)
        }
        mediaId.startsWith(PLAYLIST_PREFIX) -> {
            val parts = mediaId.removePrefix(PLAYLIST_PREFIX).split(':')
            val playlist = parts.takeIf { it.size == 2 }?.get(0)?.toLongOrNull() ?: return null
            val entry = parts[1].let { if (it.isEmpty()) null else it.toLongOrNull() ?: return null }
            PlayRequest.Playlist(playlist, entry)
        }
        mediaId.startsWith(SONG_PREFIX) -> mediaId.removePrefix(SONG_PREFIX).toLongOrNull()?.let { PlayRequest.Track(it) }
        mediaId.startsWith(ENQUEUE_PREFIX) -> enqueueOf(mediaId.removePrefix(ENQUEUE_PREFIX))
        mediaId.startsWith(QUEUE_PREFIX) -> mediaId.removePrefix(QUEUE_PREFIX).toLongOrNull()?.let { PlayRequest.QueueBlock(it) }
        else -> null
    }

private fun enqueueOf(rest: String): PlayRequest? {
    val parts = rest.split(':')
    if (parts.size != 3) return null
    val next =
        when (parts[0]) {
            "next" -> true
            "end" -> false
            else -> return null
        }
    val playlist =
        when (parts[1]) {
            "playlist" -> true
            "album" -> false
            else -> return null
        }
    return parts[2].toLongOrNull()?.let { PlayRequest.Enqueue(it, playlist, next) }
}
