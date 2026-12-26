// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.LoggedRequest
import io.github.groovist.app.core.OnlineSettings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.util.Date

/**
 * Settings → online (ONL-1): the master switch, then, while it's on, each feature's switch
 * with what it sends and to whom, the proxy (PRV-7) and the request log (PRV-6). Not shown
 * in a build with no network (PRV-8).
 */
@Composable
internal fun OnlineSection(
    core: App,
    openLog: () -> Unit,
    openFixAll: () -> Unit,
) {
    if (!remember { core.canGoOnline() }) return
    var settings by remember { mutableStateOf(load(core)) }
    var proxying by remember { mutableStateOf(false) }
    val s = settings ?: return
    val store = { new: OnlineSettings ->
        val stored =
            try {
                core.setOnlineSettings(new)
            } catch (_: AppException) {
                false
            }
        if (stored) settings = new
        // Artist photos off forgets them: the artists list goes back to covers.
        if (stored) artistPhotos.value++
        stored
    }
    Spacer(Modifier.height(Space.sectionGap))
    SectionTitle(stringResource(R.string.settings_online))
    SettingRow(
        stringResource(R.string.online_features),
        stringResource(if (s.online) R.string.online_on else R.string.online_off),
    ) { store(s.copy(online = !s.online)) }
    if (s.online) {
        SettingRow(
            stringResource(R.string.online_albums),
            stringResource(
                R.string.online_feature_value,
                onOff(s.albumLookups),
                stringResource(R.string.online_albums_sends, server(s.mirror)),
            ),
        ) { store(s.copy(albumLookups = !s.albumLookups)) }
        if (s.albumLookups) {
            SettingRow(stringResource(R.string.fix_all), stringResource(R.string.fix_all_value), onClick = openFixAll)
        }
        SettingRow(
            stringResource(R.string.online_covers),
            stringResource(R.string.online_feature_value, onOff(s.covers), stringResource(R.string.online_covers_sends)),
        ) { store(s.copy(covers = !s.covers)) }
        SettingRow(
            stringResource(R.string.online_artists),
            stringResource(
                R.string.online_feature_value,
                onOff(s.artistInfo),
                stringResource(R.string.online_artists_sends, server(s.mirror)),
            ),
        ) { store(s.copy(artistInfo = !s.artistInfo)) }
        if (s.artistInfo) {
            SettingRow(
                stringResource(R.string.online_photos),
                stringResource(R.string.online_feature_value, onOff(s.artistPhotos), stringResource(R.string.online_photos_sends)),
            ) { store(s.copy(artistPhotos = !s.artistPhotos)) }
        }
        SettingRow(
            stringResource(R.string.online_lyrics),
            stringResource(R.string.online_feature_value, onOff(s.lyrics), stringResource(R.string.online_lyrics_sends)),
        ) { store(s.copy(lyrics = !s.lyrics)) }
        // Album lookups and artist info both ask it.
        if (s.albumLookups || s.artistInfo) {
            SettingRow(
                stringResource(R.string.online_server),
                stringResource(if (s.mirror) R.string.online_server_mirror else R.string.online_server_musicbrainz),
            ) { store(s.copy(mirror = !s.mirror)) }
        }
        SettingRow(
            stringResource(R.string.online_proxy),
            s.proxy.ifEmpty { stringResource(R.string.online_proxy_none) },
        ) { proxying = true }
        SettingRow(stringResource(R.string.request_log), stringResource(R.string.request_log_value), onClick = openLog)
    }
    if (proxying) {
        ProxyDialog(s.proxy, { proxying = false }) { proxy ->
            if (store(s.copy(proxy = proxy))) proxying = false
        }
    }
}

private fun load(core: App): OnlineSettings? =
    try {
        core.onlineSettings()
    } catch (_: AppException) {
        null
    }

/** The host album lookups go to (PRV-5). */
internal fun server(mirror: Boolean): String = if (mirror) "mb.videolan.org" else "musicbrainz.org"

@Composable
private fun onOff(on: Boolean): String = stringResource(if (on) R.string.online_switch_on else R.string.online_switch_off)

/** The proxy: `socks://host:port` or `http://host:port`, or blank for none; [save] is false if it isn't one. */
@Composable
private fun ProxyDialog(
    initial: String,
    dismiss: () -> Unit,
    save: (String) -> Unit,
) {
    var proxy by remember { mutableStateOf(initial) }
    var wrong by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val done = {
        wrong = true
        save(proxy.trim())
    }
    FullScreen(dismiss) {
        Column(
            Modifier
                .fillMaxSize()
                .background(Palette.background)
                .padding(horizontal = Space.margin, vertical = 20.dp),
        ) {
            BasicText(stringResource(R.string.online_proxy), style = Type.title, modifier = Modifier.padding(bottom = Space.rowGap))
            BasicText(
                stringResource(if (wrong) R.string.online_proxy_wrong else R.string.online_proxy_hint),
                style = Type.body.copy(color = if (wrong) accent else Palette.secondary),
            )
            LineField(
                proxy,
                {
                    proxy = it
                    wrong = false
                },
                stringResource(R.string.online_proxy),
                Modifier.focusRequester(focus),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { done() }),
            )
            Spacer(Modifier.height(Space.rowGap))
            Action(stringResource(R.string.action_save), onClick = done)
            Action(stringResource(R.string.action_cancel), onClick = dismiss)
        }
    }
}

/** Every request groovist has made, newest first (PRV-6): when, the host, what it asked, the answer. */
@Composable
internal fun RequestLogScreen(core: App) {
    val log by produceState<List<LoggedRequest>?>(null, core) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.requestLog()
                } catch (_: AppException) {
                    emptyList()
                }
            }
    }
    val format = remember { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.MEDIUM) }
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        BasicText(stringResource(R.string.request_log), style = Type.title)
        Spacer(Modifier.height(Space.rowGap))
        val entries = log ?: return@Column
        if (entries.isEmpty()) {
            BasicText(stringResource(R.string.request_log_empty), style = Type.body.copy(color = Palette.secondary))
        }
        for (r in entries) {
            val answer = if (r.status.toInt() == 0) stringResource(R.string.request_no_answer) else r.status.toString()
            SettingRow(
                stringResource(R.string.request_line, r.host, answer),
                format.format(Date(r.atMs)) + "\n" + r.what,
            )
        }
    }
}
