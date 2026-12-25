// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.FixAllApplied
import io.github.groovist.app.core.FixAllItem
import io.github.groovist.app.core.FixAllState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * `update all album info` (MET-6), from settings › online: looks up every album with a gap in the
 * background (the run goes on if the screen closes) into a list to review, the sure matches
 * checked; `apply` fixes the checked ones, each with the release's front cover.
 */
@Composable
internal fun FixAllScreen(
    core: App,
    scanner: Scanner,
) {
    var state by remember { mutableStateOf(core.fixAllState()) }
    var started by remember { mutableStateOf(false) }
    // Whether a run has been started, here or before (the run outlives the screen).
    var ran by remember { mutableStateOf(state.total > 0u || state.items.isNotEmpty()) }
    var applying by remember { mutableStateOf(false) }
    var applied by remember { mutableStateOf<FixAllApplied?>(null) }
    // The user's taps; an item not tapped is checked if it's sure.
    val decided = remember { mutableStateMapOf<Long, Boolean>() }
    val checked = { item: FixAllItem -> item.release != null && (decided[item.track] ?: item.sure) }
    val scope = rememberCoroutineScope()
    val settings =
        remember {
            try {
                core.onlineSettings()
            } catch (_: AppException) {
                null
            }
        }
    val canAsk = settings != null && settings.online && settings.albumLookups
    LaunchedEffect(state.running, started) {
        while (state.running || started) {
            started = false
            delay(POLL_MS)
            state = withContext(Dispatchers.IO) { core.fixAllState() }
        }
    }
    val context = LocalContext.current
    // The run's notification needs Android 13's permission; the run goes on either way.
    var askedNotifications by remember { mutableStateOf(false) }
    val askNotifications =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
            if (state.running) showFixAllProgress(context)
        }
    // Whenever the screen, in front, sees a run (started here, or before it opened), its
    // service and notification are there: a service can only start from the foreground.
    val lifecycle by LocalLifecycleOwner.current.lifecycle
        .currentStateAsState()
    LaunchedEffect(state.running, lifecycle.isAtLeast(Lifecycle.State.RESUMED)) {
        if (!state.running || !lifecycle.isAtLeast(Lifecycle.State.RESUMED)) return@LaunchedEffect
        val ask = fixAllPermission(context)
        if (ask != null && !askedNotifications) {
            askedNotifications = true
            askNotifications.launch(ask)
        } else {
            showFixAllProgress(context)
        }
    }
    val start = {
        applied = null
        decided.clear()
        ran = true
        scope.launch {
            // It reads every album's tags: not on the main thread.
            state =
                withContext(Dispatchers.IO) {
                    try {
                        core.fixAllStart()
                    } catch (_: AppException) {
                        false
                    }
                    core.fixAllState()
                }
            started = true
        }
        Unit
    }
    val apply = {
        val tracks = state.items.filter(checked).map { it.track }
        applying = true
        scope.launch {
            applied = scanner.regroup { core.fixAllApply(tracks) }
            state = core.fixAllState()
            applying = false
        }
        Unit
    }
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        BasicText(stringResource(R.string.fix_all), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        Status(state, canAsk, ran, server(settings?.mirror == true))
        applied?.let { Applied(it) }
        when {
            applying -> Note(stringResource(R.string.fix_all_applying))
            state.running -> Action(stringResource(R.string.fix_all_stop)) { core.fixAllStop() }
            canAsk -> Action(stringResource(if (ran) R.string.fix_all_again else R.string.fix_all_start), onClick = start)
        }
        val matches = state.items.filter { it.release != null }
        val chosen = matches.count(checked)
        if (chosen > 0 && !state.running && !applying) {
            Action(pluralStringResource(R.plurals.fix_all_apply, chosen, chosen), onClick = apply)
        }
        if (matches.isNotEmpty()) {
            Spacer(Modifier.height(Space.sectionGap))
            SectionTitle(stringResource(R.string.fix_all_matches))
            for (item in matches) {
                val release = item.release ?: continue
                SettingRow(
                    item.title,
                    listOf(
                        stringResource(R.string.fix_all_release, release.title, candidateLine(release)),
                        stringResource(if (checked(item)) R.string.fix_all_checked else R.string.fix_all_unchecked),
                    ).joinToString("\n"),
                ) { decided[item.track] = !checked(item) }
            }
        }
        val unmatched = state.items.filter { it.release == null }
        if (unmatched.isNotEmpty()) {
            Spacer(Modifier.height(Space.sectionGap))
            SectionTitle(stringResource(R.string.fix_all_unmatched))
            for (item in unmatched) {
                SettingRow(item.title, item.artist)
            }
        }
    }
}

/** How often the screen reads the run's progress. */
private const val POLL_MS = 1000L

/** What the run is doing, or did; what it's for before the first. */
@Composable
private fun Status(
    s: FixAllState,
    canAsk: Boolean,
    ran: Boolean,
    server: String,
) {
    val looked = s.lookedAt.toInt()
    val total = s.total.toInt()
    when {
        !canAsk -> Note(stringResource(R.string.fix_off), accent)
        s.running -> Note(pluralStringResource(R.plurals.fix_all_running, total, looked, total))
        !ran -> Note(stringResource(R.string.fix_all_about, server))
        total == 0 -> Note(stringResource(R.string.fix_all_no_gaps))
        else -> Note(pluralStringResource(R.plurals.fix_all_done, looked, looked))
    }
    if (s.unasked > 0u) {
        Note(pluralStringResource(R.plurals.fix_all_unasked, s.unasked.toInt(), s.unasked.toInt()), accent)
    }
}

/** What the last `apply` did. */
@Composable
private fun Applied(a: FixAllApplied) {
    Note(pluralStringResource(R.plurals.fix_all_fixed, a.fixed.toInt(), a.fixed.toInt()))
    if (a.skipped > 0u) Note(pluralStringResource(R.plurals.fix_all_skipped, a.skipped.toInt(), a.skipped.toInt()), accent)
    if (a.writes.failed > 0u) Note(unwrittenText(Unwritten(false, a.writes)), accent)
}
