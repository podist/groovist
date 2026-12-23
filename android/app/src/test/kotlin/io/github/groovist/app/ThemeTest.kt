// SPDX-License-Identifier: MIT
package io.github.groovist.app

import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.ArtistPage
import io.github.groovist.app.core.ReleaseGroup
import io.github.groovist.app.core.ReleaseSection
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ThemeTest {
    @Test
    fun theStoredAccentOrMagenta() {
        assertEquals(Accent.BLUE, accentOf("BLUE"))
        // Never set, or a name this build doesn't know.
        assertEquals(Accent.MAGENTA, accentOf(null))
        assertEquals(Accent.MAGENTA, accentOf("TEAL"))
    }

    private fun tile(
        year: UInt?,
        cover: String?,
    ) = AlbumTile(0, "", "", year, cover, 1u, 1uL)

    private fun page(vararg sections: List<AlbumTile>) =
        ArtistPage(1, "", sections.map { ReleaseSection(ReleaseGroup.ALBUMS, it) }, 0u, null, null, 0uL)

    @Test
    fun anArtistPageTakesItsNewestCover() {
        // The newest with a cover, across sections, whatever their order.
        val p = page(listOf(tile(2010u, "a"), tile(2020u, null)), listOf(tile(2015u, "b"), tile(null, "c")))
        assertEquals("b", newestCover(p))
        assertNull(newestCover(page(listOf(tile(2020u, null)))))
    }
}
