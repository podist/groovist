// SPDX-License-Identifier: MIT
package io.github.groovist.app

// Pure media id mapping, apart from RustPlayer so JVM tests can load it.

/** Media ids: `track:<album>:<track>` plays the album from that track. */
private const val TRACK_PREFIX = "track:"

/** The media id that plays album [album] from track [track] (its first if null). */
internal fun playItemId(
    album: Long,
    track: Long?,
): String = "$TRACK_PREFIX$album:${track ?: ""}"

/** The album and track a media id names; null if it isn't one of ours. */
internal fun parsePlayItem(mediaId: String): Pair<Long, Long?>? {
    if (!mediaId.startsWith(TRACK_PREFIX)) return null
    val parts = mediaId.removePrefix(TRACK_PREFIX).split(':')
    if (parts.size != 2) return null
    val album = parts[0].toLongOrNull() ?: return null
    val track = if (parts[1].isEmpty()) null else parts[1].toLongOrNull() ?: return null
    return album to track
}
