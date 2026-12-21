// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

/** The 26 letters a letter jump list always shows, after `#`. */
private val LATIN = ('A'..'Z').map { it.toString() }

/** A letter jump list's cells: `#`, A to Z, then any other letter in [present], in order. */
fun letterCells(
    symbol: String,
    present: Collection<String>,
): List<String> = listOf(symbol) + LATIN + present.filter { it != symbol && it !in LATIN }.distinct().sorted()

/** A decade jump list's cells: every decade from the first to the last year, then [undated]. */
fun decadeCells(
    years: Collection<Int>,
    undated: String?,
    label: (Int) -> String,
): List<String> {
    val decades = years.map { it / 10 * 10 }
    val cells = if (decades.isEmpty()) emptyList() else (decades.min()..decades.max() step 10).map(label)
    return cells + listOfNotNull(undated)
}

/**
 * Metro's jump list (BRW-4, BRW-5): a full-screen grid over the list. The cells in [present]
 * are accent tiles that [pick] one; the others are grey and do nothing. Back closes it.
 */
@Composable
fun JumpList(
    cells: List<String>,
    present: Set<String>,
    columns: Int,
    dismiss: () -> Unit,
    pick: (String) -> Unit,
) {
    Dialog(dismiss, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Palette.background.copy(alpha = 0.92f)).safeDrawingPadding()) {
            LazyVerticalGrid(
                GridCells.Fixed(columns),
                contentPadding = PaddingValues(Space.margin),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(cells, key = { it }) { cell ->
                    val on = cell in present
                    Box(
                        Modifier
                            .aspectRatio(if (columns > 2) 1f else 2f)
                            .background(if (on) accent else Palette.ghost)
                            .then(
                                if (on) {
                                    Modifier.semantics { role = Role.Button }.tiltPressable { pick(cell) }
                                } else {
                                    Modifier.semantics { disabled() }
                                },
                            ),
                        contentAlignment = Alignment.BottomStart,
                    ) {
                        BasicText(
                            cell,
                            style = Type.title.copy(color = if (on) Palette.primary else Palette.secondary),
                            modifier = Modifier.padding(start = 8.dp, bottom = 4.dp),
                        )
                    }
                }
            }
        }
    }
}
