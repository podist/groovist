// SPDX-License-Identifier: MIT
package io.github.groovist.app

import io.github.groovist.app.core.LyricLine
import org.junit.Assert.assertEquals
import org.junit.Test

class LyricsTest {
    private val lines = listOf(1_000u, 2_000u, 2_000u, 5_000u).map { LyricLine(it, "") }

    @Test
    fun the_current_line_is_the_last_to_have_started() {
        assertEquals(-1, currentLine(lines, 999))
        assertEquals(0, currentLine(lines, 1_000))
        assertEquals(0, currentLine(lines, 1_999))
        // Two lines at once: the later one.
        assertEquals(2, currentLine(lines, 2_000))
        assertEquals(3, currentLine(lines, 60_000))
        assertEquals(-1, currentLine(emptyList(), 5_000))
    }
}
