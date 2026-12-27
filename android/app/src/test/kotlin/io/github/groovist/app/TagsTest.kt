// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Test

class TagsTest {
    @Test
    fun valuesSplitAtSemicolonsWithoutBlanks() {
        assertEquals(listOf("Band", "Guest"), parseValues(" Band ; Guest;; ", list = true))
        assertEquals(listOf("Blue"), parseValues("Blue", list = true))
        assertEquals(emptyList<String>(), parseValues("  ", list = true))
    }

    @Test
    fun otherFieldsKeepSemicolonsAndLineBreaks() {
        assertEquals(listOf("one; two\nthree"), parseValues(" one; two\nthree ", list = false))
        assertEquals(true, isList("ARTIST", 1))
        assertEquals(true, isList("COMMENT", 2))
        assertEquals(false, isList("LYRICS", 1))
    }
}
