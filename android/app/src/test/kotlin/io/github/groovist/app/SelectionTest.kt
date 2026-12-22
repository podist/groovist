// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Test

class SelectionTest {
    @Test
    fun selectionKeepsItsOrder() {
        val picked = emptyList<Long>().toggled(3).toggled(1).toggled(2)
        assertEquals(listOf(3L, 1L, 2L), picked)
        // Taken out, then back in at the end.
        assertEquals(listOf(3L, 2L, 1L), picked.toggled(1).toggled(1))
    }
}
