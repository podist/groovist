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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.clearCrashReports
import io.github.groovist.app.core.crashReportCount
import io.github.groovist.app.core.exportCrashReports
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.IOException

/** Settings (design notes, "Settings"), in sections. Only crash reports so far. */
@Composable
fun SettingsScreen(crashDir: String) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        BasicText(stringResource(R.string.settings), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        CrashSection(crashDir)
    }
}

/** What the crash rows last did, shown in place of their usual value. */
private sealed interface CrashResult {
    data object Exported : CrashResult

    data class Failed(
        val message: String,
    ) : CrashResult
}

/**
 * Crash reports (PRV-9): saved to a file the user picks, through the system's file picker,
 * then deleted from the phone if they want. Nothing is sent anywhere.
 */
@Composable
private fun CrashSection(dir: String) {
    var count by remember { mutableStateOf<UInt?>(null) }
    var result by remember { mutableStateOf<CrashResult?>(null) }
    val scope = rememberCoroutineScope()
    // The app's context, not the activity's: the write can outlast this screen.
    val context = LocalContext.current.applicationContext

    suspend fun recount() {
        try {
            count = withContext(Dispatchers.IO) { crashReportCount(dir) }
        } catch (e: AppException) {
            result = CrashResult.Failed(e.message.orEmpty())
        }
    }
    LaunchedEffect(dir) { recount() }
    val save =
        rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(CRASH_TYPE)) { uri ->
            if (uri == null) return@rememberLauncherForActivityResult
            scope.launch {
                result =
                    withContext(Dispatchers.IO) {
                        try {
                            val text = exportCrashReports(dir)
                            val out = context.contentResolver.openOutputStream(uri) ?: throw IOException(uri.toString())
                            out.use { it.write(text.encodeToByteArray()) }
                            CrashResult.Exported
                        } catch (e: AppException) {
                            CrashResult.Failed(e.message.orEmpty())
                        } catch (e: IOException) {
                            CrashResult.Failed(e.message.orEmpty())
                        }
                    }
            }
        }
    SectionTitle(stringResource(R.string.settings_crash))
    val failed = (result as? CrashResult.Failed)?.let { stringResource(R.string.crash_failed, it.message) }
    val n = count
    if (n == null) {
        // Still counting, or the count failed: then say so.
        failed?.let { SettingRow(stringResource(R.string.crash_export), it) }
        return
    }
    if (n == 0u) {
        SettingRow(stringResource(R.string.crash_none), failed ?: stringResource(R.string.crash_none_value))
        return
    }
    val saved = pluralStringResource(R.plurals.crash_count, n.toInt(), n.toInt())
    val exported = if (result == CrashResult.Exported) stringResource(R.string.crash_exported) else null
    SettingRow(stringResource(R.string.crash_export), failed ?: exported ?: saved) { save.launch(CRASH_NAME) }
    SettingRow(stringResource(R.string.crash_clear), stringResource(R.string.crash_clear_value)) {
        scope.launch {
            result =
                try {
                    withContext(Dispatchers.IO) { clearCrashReports(dir) }
                    null
                } catch (e: AppException) {
                    CrashResult.Failed(e.message.orEmpty())
                }
            recount()
        }
    }
}

private const val CRASH_TYPE = "text/plain"
private const val CRASH_NAME = "groovist-crashes.txt"

@Composable
private fun SectionTitle(text: String) {
    BasicText(text, style = Type.item.copy(color = accent))
}
