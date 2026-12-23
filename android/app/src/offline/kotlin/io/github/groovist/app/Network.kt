// SPDX-License-Identifier: MIT
package io.github.groovist.app

import io.github.groovist.app.core.Fetcher

/** The offline flavour has no network (PRV-8): no fetcher, so nothing can be asked. */
internal fun networkFetcher(): Fetcher? = null
