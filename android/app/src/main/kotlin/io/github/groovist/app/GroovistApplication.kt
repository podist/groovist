// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.app.Application
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppConfig
import io.github.groovist.app.core.AppException

/** Creates the one Rust [App] for the process. */
class GroovistApplication : Application() {
    /** The Rust core; null if it couldn't start (see [startupError]). */
    var core: App? = null
        private set

    /** Why the core couldn't start (e.g. a database from a newer version), shown instead of the UI. */
    var startupError: String? = null
        private set

    override fun onCreate() {
        super.onCreate()
        try {
            // userdata.db where backup looks (BAK-1); library.db where it doesn't (BAK-2).
            core = App(AppConfig(userdataDir = filesDir.path, libraryDir = noBackupFilesDir.path))
        } catch (e: AppException) {
            // A crash here would loop on every launch with no message.
            startupError = e.message.orEmpty()
        }
    }
}
