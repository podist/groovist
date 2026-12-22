// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.app.Application
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppConfig
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.installCrashCapture
import io.github.groovist.app.core.recordJvmCrash
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob

/** Creates the one Rust [App] for the process. */
class GroovistApplication : Application() {
    /** The Rust core; null if it couldn't start (see [startupError]). */
    var core: App? = null
        private set

    /** The Rust player's state and errors; null with [core], or if it couldn't start. */
    var player: PlayerFlows? = null
        private set

    /** The library scanner; null with [core]. */
    var scanner: Scanner? = null
        private set

    /** The process's background work (scans): outlives every screen. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** Why the core couldn't start (e.g. a database from a newer version), shown instead of the UI. */
    var startupError: String? = null
        private set

    /** Crash reports (PRV-9): on the phone only, out of backups. */
    val crashDir: String by lazy { noBackupFilesDir.resolve("crashes").path }

    override fun onCreate() {
        super.onCreate()
        captureCrashes()
        try {
            // userdata.db where backup looks (BAK-1); library.db where it doesn't (BAK-2).
            val app = App(AppConfig(userdataDir = filesDir.path, libraryDir = noBackupFilesDir.path))
            core = app
            scanner = Scanner(this, app, scope)
            val flows = PlayerFlows()
            // Only a thread: the audio output opens on the first album played.
            app.startPlayer(flows, DocumentOpener(this, app))
            player = flows
        } catch (e: AppException) {
            // A crash here would loop on every launch with no message.
            startupError = e.message.orEmpty()
        }
    }

    /** Rust panics and uncaught JVM exceptions become crash reports in [crashDir]. */
    private fun captureCrashes() {
        installCrashCapture(crashDir)
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            try {
                recordJvmCrash(crashDir, "thread '${thread.name}': ${error.stackTraceToString()}")
            } catch (_: Throwable) {
                // Reporting must not hide the crash; the system still gets it below.
            }
            previous?.uncaughtException(thread, error)
        }
    }
}
