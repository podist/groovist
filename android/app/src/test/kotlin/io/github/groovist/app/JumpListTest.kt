// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Test

class JumpListTest {
    @Test
    fun lettersAreHashAThroughZThenOtherLetters() {
        val cells = letterCells("#", listOf("B", "Ж", "#", "Ä", "Ж"))
        assertEquals(listOf("#") + ('A'..'Z').map { it.toString() } + listOf("Ä", "Ж"), cells)
    }

    @Test
    fun decadesFillTheGapsAndEndWithUndated() {
        assertEquals(
            listOf("1970s", "1980s", "1990s", "no year"),
            decadeCells(listOf(1999, 1973, 1990), "no year") { "${it}s" },
        )
        assertEquals(emptyList<String>(), decadeCells(emptyList(), null) { "${it}s" })
    }
}
