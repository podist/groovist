// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context

/** The offline flavour can't look anything up, so it has no run to show. */
@Suppress("UNUSED_PARAMETER")
internal fun showFixAllProgress(context: Context) = Unit

/** Nothing to ask for: there's no notification. */
@Suppress("UNUSED_PARAMETER")
internal fun fixAllPermission(context: Context): String? = null
