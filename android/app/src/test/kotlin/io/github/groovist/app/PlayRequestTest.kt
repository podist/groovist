// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PlayRequestTest {
    @Test
    fun requestsRoundTrip() {
        for (r in listOf(
            PlayRequest.Album(12, 345),
            PlayRequest.Album(12, null),
            PlayRequest.Albums(listOf(3, 1, 2)),
            PlayRequest.Shuffle(songs = true, artist = null),
            PlayRequest.Shuffle(songs = false, artist = 7),
            PlayRequest.Playlist(4, null),
            PlayRequest.Playlist(4, 12),
            PlayRequest.PlaylistShuffle(songs = true, playlist = 4),
            PlayRequest.PlaylistShuffle(songs = false, playlist = 4),
            PlayRequest.Track(9),
            PlayRequest.QueueBlock(5),
            PlayRequest.Enqueue(3, playlist = false, next = true),
            PlayRequest.Enqueue(4, playlist = true, next = false),
        )) {
            assertEquals(r, parsePlayRequest(r.mediaId()))
        }
    }

    @Test
    fun othersAreNotOurs() {
        for (id in listOf(
            "",
            "track:",
            "track:x:1",
            "track:1:x",
            "track:1",
            "track:1:2:3",
            "albums:",
            "albums:1,x",
            "shuffle:",
            "shuffle:songs",
            "shuffle:tracks:",
            "shuffle:albums:x",
            "playlist:",
            "playlist:4",
            "playlist:x:0",
            "playlist:4:x",
            "playlist-shuffle:songs",
            "playlist-shuffle:songs:",
            "playlist-shuffle:tracks:4",
            "song:",
            "song:x",
            "queue:",
            "queue:x",
            "enqueue:",
            "enqueue:next:album",
            "enqueue:soon:album:1",
            "enqueue:next:song:1",
            "enqueue:next:album:x",
            "episode:1",
            "12",
        )) {
            assertNull(id, parsePlayRequest(id))
        }
    }
}
