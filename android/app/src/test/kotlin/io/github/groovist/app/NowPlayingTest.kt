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
        scrubbing = false,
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

    @Test
    fun scrubbingSlowsInStepsDownFromTheBar() {
        // Above the bar or within the first step: full; then half, quarter, fine, and fine on.
        assertEquals(listOf(0, 0, 1, 2, 3, 3), listOf(0f, 39f, 40f, 85f, 121f, 900f).map { scrubSpeed(it, 40f) })
    }

    @Test
    fun eachZoomShowsAsManyBars() {
        assertEquals(listOf(120u, 240u, 600u, 2400u), SCRUB_SPEEDS.map { zoomBins(it) })
    }

    @Test
    fun aZoomedFingerAtAnEndScrollsOnTowardIt() {
        // The strips: 48 px each end of a 1000 px bar.
        assertEquals(0f, edgeDepth(500f, 1000f, 48f), 0f)
        assertEquals(-0.5f, edgeDepth(24f, 1000f, 48f), 1e-6f)
        assertEquals(-1f, edgeDepth(-30f, 1000f, 48f), 0f)
        assertEquals(1f, edgeDepth(1000f, 1000f, 48f), 0f)
        // Fine (a twentieth), all the way in, for a second: a view's width back.
        assertEquals(0.05f, edgeScrolled(0.1f, -1f, 3, 1f), 1e-6f)
        // Not past the start; and at full speed, nothing.
        assertEquals(0f, edgeScrolled(0.01f, -1f, 3, 1f), 0f)
        assertEquals(0.1f, edgeScrolled(0.1f, -1f, 0, 1f), 0f)
    }

    @Test
    fun theZoomKeepsThePlayPositionUnderTheFinger() {
        // Full span: the whole track, wherever it plays.
        assertEquals(0f, zoomStart(1f, 0.8f, 0.8f), 1e-6f)
        // Zoomed: the play position under the finger.
        assertEquals(0.4f, zoomStart(0.5f, 0.6f, 0.4f), 1e-6f)
        assertEquals(0.775f, zoomStart(0.05f, 0.8f, 0.5f), 1e-6f)
        // Near the ends the view stops at them: the start in reach of a finger mid-bar.
        assertEquals(0f, zoomStart(0.05f, 0.01f, 0.5f), 1e-6f)
        assertEquals(0.95f, zoomStart(0.05f, 0.99f, 0.5f), 1e-6f)
    }

    @Test
    fun scrubbingMovesWithTheFingerAtItsSpeed() {
        assertEquals(0.6f, scrubbed(0.5f, 100f, 1000f, 0), 1e-6f)
        assertEquals(0.505f, scrubbed(0.5f, 100f, 1000f, 3), 1e-6f)
        // Held at the ends.
        assertEquals(1f, scrubbed(0.95f, 200f, 1000f, 0), 0f)
        assertEquals(0f, scrubbed(0.01f, -200f, 1000f, 1), 0f)
    }
}
