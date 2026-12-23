// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Test

class ThemeTest {
    @Test
    fun theStoredAccentOrMagenta() {
        assertEquals(Accent.BLUE, accentOf("BLUE"))
        // Never set, or a name this build doesn't know.
        assertEquals(Accent.MAGENTA, accentOf(null))
        assertEquals(Accent.MAGENTA, accentOf("TEAL"))
    }
}
