// SPDX-License-Identifier: MIT
package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Test

class LicencesTest {
    @Test
    fun lines_join_within_a_paragraph_and_paragraphs_stay_apart() {
        val text =
            "Permission is hereby granted, free of charge, to any person\n  obtaining a copy\r\n\n   \n" +
                "THE SOFTWARE IS PROVIDED\n\"AS IS\".\n"
        assertEquals(
            "Permission is hereby granted, free of charge, to any person obtaining a copy\n\nTHE SOFTWARE IS PROVIDED \"AS IS\".",
            reflow(text),
        )
    }

    @Test
    fun list_items_keep_their_own_lines() {
        val text = "Conditions:\n1. Redistributions of source\n   code must retain\n2. Binary forms\n(a) one\n- two\n* three"
        assertEquals("Conditions:\n1. Redistributions of source code must retain\n2. Binary forms\n(a) one\n- two\n* three", reflow(text))
    }
}
