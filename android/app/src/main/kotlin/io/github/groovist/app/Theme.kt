// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.groovist.app.core.App
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The colors: true black, white and one grey. The accent is separate: the user picks it ([Accent]). */
object Palette {
    /** True black (OLED). */
    val background = Color(0xFF000000)
    val primary = Color(0xFFFFFFFF)
    val secondary = Color(0xFF8A8A8A)

    /** The progress line's track. */
    val ghost = Color(0xFF2C2C2C)
}

/**
 * The six Metro accents to choose from, magenta by default, as podist's. Only for progress,
 * selection, focus, the playing track's title and the current queue block (design notes).
 */
enum class Accent(
    val color: Color,
    @StringRes val label: Int,
) {
    MAGENTA(Color(0xFFE8559A), R.string.accent_magenta),
    ORANGE(Color(0xFFF09609), R.string.accent_orange),
    BLUE(Color(0xFF1BA1E2), R.string.accent_blue),
    GREEN(Color(0xFF339933), R.string.accent_green),
    LIME(Color(0xFF8CBF26), R.string.accent_lime),
    RED(Color(0xFFE51400), R.string.accent_red),
}

/** Selawik 1.01: Light for the large sizes only, Regular for everything else. */
val Selawik =
    FontFamily(
        Font(R.font.selawik_light, FontWeight.Light),
        Font(R.font.selawik_regular, FontWeight.Normal),
    )

/** The type scale, as podist's. Sizes are `sp`: they follow the system font size. */
object Type {
    private val base = TextStyle(fontFamily = Selawik, color = Palette.primary)

    /** Pivot header: lowercase, bleeds off the right edge. */
    val display = base.copy(fontSize = 56.sp, fontWeight = FontWeight.Light)

    /** Actions (Windows Phone's "extra large"). */
    val action =
        base.copy(
            fontSize = 32.sp,
            fontWeight = FontWeight.Light,
            // The glyphs centered in their line, not riding low on Selawik's tall line box:
            // an action lines up with what's beside it.
            lineHeight = 36.sp,
            lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.Both),
        )

    /** Album and artist names in lists. */
    val listTitle = base.copy(fontSize = 24.sp, fontWeight = FontWeight.Normal)

    /** Section headers in long lists (years, letters, artists): jump list targets. */
    val header = base.copy(fontSize = 34.sp, fontWeight = FontWeight.Light)

    /** Screen titles, the now-playing title. */
    val title = base.copy(fontSize = 28.sp, fontWeight = FontWeight.Light)

    /** Row titles. */
    val item = base.copy(fontSize = 19.sp, fontWeight = FontWeight.Normal)

    /** Descriptions. */
    val body = base.copy(fontSize = 15.sp, fontWeight = FontWeight.Normal)

    /** Secondary lines, timestamps. */
    val meta = base.copy(fontSize = 12.sp, fontWeight = FontWeight.Normal, color = Palette.secondary)
}

/** The spacing, as podist's. */
object Space {
    /** The left margin, everywhere. */
    val margin = 20.dp

    /** Between rows. */
    val rowGap = 14.dp

    /** Artwork in rows: square, no rounded corners. */
    val rowArt = 44.dp

    /** The smallest touch target. */
    val touch = 48.dp

    /** An action's row. */
    val actionRow = 64.dp

    /** Between a list and the actions after it. */
    val sectionGap = 40.dp
}

private val LocalAccent = staticCompositionLocalOf { Accent.MAGENTA }

/** Changes the accent everywhere (settings → look). */
internal val LocalSetAccent = staticCompositionLocalOf<(Accent) -> Unit> { {} }

/** Album and artist pages take their accent from the artwork (BRW-13), and the switch for it. */
internal val LocalArtworkAccent = staticCompositionLocalOf { false }
internal val LocalSetArtworkAccent = staticCompositionLocalOf<(Boolean) -> Unit> { {} }

/** A page's own accent, from its artwork, over the user's. */
private val LocalPageAccent = staticCompositionLocalOf<Color?> { null }

internal const val ARTWORK_ACCENT_KEY = "artwork_accent"

/** The look settings: the user's accent, and whether album and artist pages take the artwork's. */
data class Look(
    val accent: Accent = Accent.MAGENTA,
    val artworkAccent: Boolean = false,
)

internal const val ON = "on"
internal const val OFF = "off"

/** The accent the user picked (BRW-12), magenta if none or one this build doesn't know. */
internal fun accentOf(stored: String?): Accent = Accent.entries.firstOrNull { it.name == stored } ?: Accent.MAGENTA

internal const val ACCENT_KEY = "accent"

/** The accent color in use. */
val accent: Color
    @Composable
    @ReadOnlyComposable
    get() = LocalPageAccent.current ?: LocalAccent.current.color

/** Provides [accent] to everything inside, and [setAccent] to change it. */
@Composable
fun GroovistTheme(
    accent: Accent = Accent.MAGENTA,
    setAccent: (Accent) -> Unit = {},
    artworkAccent: Boolean = false,
    setArtworkAccent: (Boolean) -> Unit = {},
    content: @Composable () -> Unit,
) {
    CompositionLocalProvider(
        LocalAccent provides accent,
        LocalSetAccent provides setAccent,
        LocalArtworkAccent provides artworkAccent,
        LocalSetArtworkAccent provides setArtworkAccent,
        content = content,
    )
}

/**
 * [content] with the accent of the cover at [coverPath] (BRW-13), when that's on and the
 * cover has a vivid colour; the user's accent otherwise, and until it's known (once a
 * session: kept, so going back to a page doesn't flash the other).
 */
@Composable
internal fun ArtworkAccent(
    core: App,
    coverPath: String?,
    content: @Composable () -> Unit,
) {
    val on = LocalArtworkAccent.current
    val color by produceState(if (on) coverAccents[coverPath] else null, on, coverPath) {
        value =
            when {
                !on || coverPath == null -> null
                coverPath in coverAccents -> coverAccents[coverPath]
                else -> {
                    val c =
                        withContext(Dispatchers.IO) {
                            runCatching { core.coverAccent(coverPath) }.getOrNull()?.let { Color(OPAQUE or it.toInt()) }
                        }
                    coverAccents[coverPath] = c
                    c
                }
            }
    }
    CompositionLocalProvider(LocalPageAccent provides color, content = content)
}

/** Covers' accents found this session, by path (null: none); main thread only. */
private val coverAccents = mutableMapOf<String, Color?>()

private const val OPAQUE = 0xFF shl 24

/** The accent in use, itself (not its color). */
internal val currentAccent: Accent
    @Composable
    @ReadOnlyComposable
    get() = LocalAccent.current
