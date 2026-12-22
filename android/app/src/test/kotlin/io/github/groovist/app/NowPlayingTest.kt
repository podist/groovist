// SPDX-License-Identifier: MIT
package io.github.groovist.app

import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import io.github.groovist.app.core.QueueItem
import io.github.groovist.app.core.QueueTrack
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NowPlayingTest {
    private fun track(id: Long) = QueueTrack(id, "t$id", "", "album", 7, "band", 200_000uL, null)

    private fun state(
        state: PlaybackState,
        index: UInt?,
        durationMs: ULong? = null,
    ) = PlayerState(
        state = state,
        queue = listOf(QueueItem(1uL, 2u, track(12)), QueueItem(1uL, 3u, track(13))),
        index = index,
        queueVersion = 0uL,
        blockTracks = 11u,
        positionMs = 5_000uL,
        durationMs = durationMs,
        audioSessionId = null,
        lastCommand = 0uL,
        underruns = 0uL,
        xruns = 0uL,
        stream = null,
    )

    @Test
    fun theCurrentTrackAndItsPlace() {
        val now = state(PlaybackState.PLAYING, 1u, durationMs = 199_000uL).now()!!
        assertEquals(13L, now.track.id)
        assertEquals(true, now.playing)
        assertEquals(5_000L, now.positionMs)
        // As decoded, once open.
        assertEquals(199_000L, now.durationMs)
        // Index 3 in its block: track 4 of 11.
        assertEquals(4 to 11, now.number to now.of)
    }

    @Test
    fun theLibrarysLengthUntilOpenAndPausedIsNotPlaying() {
        val now = state(PlaybackState.PAUSED, 0u).now()!!
        assertEquals(false, now.playing)
        assertEquals(200_000L, now.durationMs)
        assertEquals(true, state(PlaybackState.BUFFERING, 0u).now()!!.playing)
    }

    @Test
    fun nothingQueuedIsNothing() {
        assertNull(state(PlaybackState.IDLE, null).now())
        assertNull(state(PlaybackState.IDLE, 5u).now())
    }

    @Test
    fun clock() {
        assertEquals("0:00", formatClock(-1))
        assertEquals("4:06", formatClock(246_900))
        assertEquals("1:02:03", formatClock(3_723_000))
    }
}
