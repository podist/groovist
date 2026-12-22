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
            "episode:1",
            "12",
        )) {
            assertNull(id, parsePlayRequest(id))
        }
    }
}
