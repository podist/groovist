// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PlayItemTest {
    @Test
    fun anAlbumAndTrackRoundTrip() {
        assertEquals(12L to 345L, parsePlayItem(playItemId(12, 345)))
        assertEquals(12L to null, parsePlayItem(playItemId(12, null)))
    }

    @Test
    fun othersAreNotOurs() {
        for (id in listOf("", "track:", "track:x:1", "track:1:x", "track:1", "track:1:2:3", "episode:1", "12")) {
            assertNull(id, parsePlayItem(id))
        }
    }
}
