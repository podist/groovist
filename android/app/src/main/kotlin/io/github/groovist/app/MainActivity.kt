// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp

/** The one activity: the library pivot (design notes, "Library pivot"). */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { GroovistTheme { Library() } }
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
