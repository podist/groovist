// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AppException

/** The one activity: the library pivot (design notes, "Library pivot"). */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // Edge to edge on every version, not only 15+ where it's forced, and always the dark
        // style (light icons, no light scrim): the app is black whatever the system theme.
        // safeDrawingPadding keeps content clear of the bars.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        val error = (application as GroovistApplication).startupError
        setContent { GroovistTheme { if (error != null) StartupError(error) else Library() } }
    }

    override fun onStop() {
        super.onStop()
        // In the background a backup may run: fold the log into userdata.db first (BAK-3).
        try {
            (application as GroovistApplication).core?.checkpointDb()
        } catch (_: AppException) {
            // A reader held the log; the next stop tries again.
        }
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

/** `albums · artists · playlists`. The pages are empty until the library lands (M1). */
@Composable
private fun Library() {
    val labels =
        listOf(
            stringResource(R.string.pivot_albums),
            stringResource(R.string.pivot_artists),
            stringResource(R.string.pivot_playlists),
        )
    val state = rememberPivotState(labels.size, 0)
    Box(
        Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPadding(),
    ) {
        PivotScreen(labels, state, Modifier.fillMaxSize().padding(top = 8.dp)) {
            Box(Modifier.fillMaxSize())
        }
    }
}
