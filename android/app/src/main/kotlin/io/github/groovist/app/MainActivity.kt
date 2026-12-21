// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App

/** The one activity: the library pivot (design notes, "Library pivot"). */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // Edge to edge on every version, not only 15+ where it's forced, and always the dark
        // style (light icons, no light scrim): the app is black whatever the system theme.
        // safeDrawingPadding keeps content clear of the bars.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        val app = application as GroovistApplication
        val error = app.startupError
        val scanner = app.scanner
        setContent {
            GroovistTheme {
                val core = app.core
                if (error != null || scanner == null || core == null) {
                    StartupError(error.orEmpty())
                } else {
                    Home(app.crashDir, core, scanner)
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        // On app open, at most every five minutes (LIB-3).
        (application as GroovistApplication).scanner?.scanIfDue()
    }
}

/** The core couldn't start: say why, in place of the library. */
@Composable
private fun StartupError(message: String) {
    Column(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding()
            .padding(horizontal = Space.margin, vertical = 20.dp),
    ) {
        BasicText(stringResource(R.string.startup_failed), style = Type.title)
        BasicText(message, style = Type.body.copy(color = Palette.secondary), modifier = Modifier.padding(top = Space.rowGap))
    }
}

/** The library, and settings one level over it; back returns. */
@Composable
private fun Home(
    crashDir: String,
    core: App,
    scanner: Scanner,
) {
    var settings by rememberSaveable { mutableStateOf(false) }
    // The album open over the library, if any.
    var album by rememberSaveable { mutableStateOf<Long?>(null) }
    // Held here so the page last open is kept while settings is over it.
    val pivot = rememberPivotState(PAGES, 0)
    BackHandler(enabled = settings) { settings = false }
    BackHandler(enabled = !settings && album != null) { album = null }
    Box(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding(),
    ) {
        val open = album
        when {
            settings -> SettingsScreen(crashDir, scanner)
            open != null -> AlbumScreen(core, open)
            else -> Library(pivot, core, scanner, openAlbum = { album = it }) { settings = true }
        }
    }
}

/**
 * `albums · artists · playlists`. `artists` and `playlists` are empty until they land. The
 * `settings` action at the foot is provisional: where it sits is settled with `search` in
 * M1's design rounds.
 */
@Composable
private fun Library(
    state: PagerState,
    core: App,
    scanner: Scanner,
    openAlbum: (Long) -> Unit,
    openSettings: () -> Unit,
) {
    val labels =
        listOf(
            stringResource(R.string.pivot_albums),
            stringResource(R.string.pivot_artists),
            stringResource(R.string.pivot_playlists),
        )
    Column(Modifier.fillMaxSize()) {
        PivotScreen(labels, state, Modifier.weight(1f).padding(top = 8.dp)) { page ->
            if (page.mod(PAGES) == 0) AlbumsPage(core, scanner, openAlbum) else Box(Modifier.fillMaxSize())
        }
        Action(stringResource(R.string.settings), Modifier.padding(horizontal = Space.margin), onClick = openSettings)
    }
}

private const val PAGES = 3
