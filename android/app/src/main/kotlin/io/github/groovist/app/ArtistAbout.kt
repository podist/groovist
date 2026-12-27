// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.util.Log
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.net.toUri
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.ArtistInfo
import io.github.groovist.app.core.ArtistLinkKind
import io.github.groovist.app.core.NetException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.util.Locale

/** Bumped when artist photos change, so the artists list shows them (ONL-5). */
internal val artistPhotos = kotlinx.coroutines.flow.MutableStateFlow(0)

private sealed interface Online {
    /** Artist info is off, or this build can't go online: only library facts (ONL-5). */
    data object Off : Online

    data object Asking : Online

    data class Failed(
        val error: NetException,
    ) : Online

    data class Found(
        val info: ArtistInfo,
    ) : Online
}

/**
 * What artist info found online for artist [id] (ONL-5, ONL-7 to ONL-9): photo, bio and
 * links, each with its credit (OSS-3). Nothing is asked until [shown]; then once, kept
 * until `search again`.
 */
@Composable
internal fun ArtistOnline(
    core: App,
    id: Long,
    shown: Boolean,
) {
    var opened by remember(id) { mutableStateOf(false) }
    if (shown) opened = true
    if (!opened) return
    // Bumped by `search again`: asks again rather than use kept answers.
    var searches by remember(id) { mutableIntStateOf(0) }
    var state by remember(id) { mutableStateOf<Online>(Online.Asking) }
    LaunchedEffect(id, searches) {
        // Said at once, so `search again` shows it's asking.
        state = Online.Asking
        state =
            withContext(Dispatchers.IO) {
                val on =
                    try {
                        core.canGoOnline() && core.onlineSettings().let { it.online && it.artistInfo }
                    } catch (_: AppException) {
                        false
                    }
                if (!on) return@withContext Online.Off
                try {
                    core.artistInfo(id, wikipediaLanguage(), searches > 0)?.let { Online.Found(it) } ?: Online.Off
                } catch (e: NetException) {
                    if (e is NetException.Off) Online.Off else Online.Failed(e)
                }
            }
    }
    // A photo found (or gone) changes the artists list's picture.
    LaunchedEffect(state) { if (state is Online.Found) artistPhotos.value++ }
    val context = LocalContext.current
    Column(Modifier.padding(top = Space.sectionGap)) {
        when (val s = state) {
            Online.Off -> return@Column
            Online.Asking -> Note(stringResource(R.string.fix_asking))
            is Online.Failed -> {
                Note(failure(s.error), accent)
                Action(stringResource(R.string.fix_search_again)) { searches++ }
            }
            is Online.Found -> {
                Found(s.info) { open(context, it) }
                Spacer(Modifier.height(Space.rowGap))
                Action(stringResource(R.string.fix_search_again)) { searches++ }
            }
        }
    }
}

/**
 * The phone's language as Wikipedia names it: the modern code (`he`, not Java's old `iw`),
 * and Norwegian Bokmål's Wikipedia is `no`.
 */
private fun wikipediaLanguage(): String =
    Locale
        .getDefault()
        .toLanguageTag()
        .substringBefore('-')
        .lowercase(Locale.ROOT)
        .let { if (it == "nb") "no" else it }

@Composable
private fun Found(
    info: ArtistInfo,
    open: (String) -> Unit,
) {
    if (!info.found) {
        Note(stringResource(R.string.artist_unknown))
        return
    }
    info.photo?.let { photo ->
        val bitmap = remember(photo.image) { BitmapFactory.decodeByteArray(photo.image, 0, photo.image.size)?.asImageBitmap() }
        bitmap?.let {
            Image(
                it,
                contentDescription = null,
                contentScale = ContentScale.FillWidth,
                modifier = Modifier.fillMaxWidth(),
            )
            val credit =
                when {
                    photo.author.isNotEmpty() && photo.licence.isNotEmpty() ->
                        stringResource(R.string.artist_photo_credit, photo.author, photo.licence)
                    photo.author.isNotEmpty() -> stringResource(R.string.artist_photo_by, photo.author)
                    else -> stringResource(R.string.artist_photo_commons)
                }
            BasicText(
                credit,
                style = Type.meta,
                modifier =
                    Modifier
                        .padding(bottom = Space.rowGap)
                        .tiltPressable { open(photo.pageUrl) }
                        .heightIn(min = Space.touch)
                        .wrapContentHeight(),
            )
        }
    }
    info.bio?.let { bio ->
        BasicText(bio, style = Type.body)
        info.bioUrl?.let { url ->
            BasicText(
                stringResource(R.string.artist_bio_source),
                style = Type.meta,
                modifier =
                    Modifier
                        .padding(bottom = Space.rowGap)
                        .tiltPressable { open(url) }
                        .heightIn(min = Space.touch)
                        .wrapContentHeight(),
            )
        }
    }
    if (info.links.isNotEmpty()) {
        Spacer(Modifier.height(Space.rowGap))
        SectionTitle(stringResource(R.string.artist_links))
        for (link in info.links) {
            SettingRow(linkName(link.kind), link.domain) { open(link.url) }
        }
    }
}

@Composable
private fun linkName(kind: ArtistLinkKind): String =
    stringResource(
        when (kind) {
            ArtistLinkKind.HOMEPAGE -> R.string.artist_link_homepage
            ArtistLinkKind.BANDCAMP -> R.string.artist_link_bandcamp
            ArtistLinkKind.TICKETS -> R.string.artist_tour_dates
        },
    )

/** Opens [url] in the user's browser, never in the app (ONL-10). */
private fun open(
    context: Context,
    url: String,
) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, url.toUri()).addCategory(Intent.CATEGORY_BROWSABLE))
    } catch (e: ActivityNotFoundException) {
        Log.w("groovist", "no browser for a link", e)
    }
}
