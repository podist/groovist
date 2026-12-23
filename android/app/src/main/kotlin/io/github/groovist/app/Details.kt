// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.text.format.Formatter
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumFormats
import io.github.groovist.app.core.AlbumTag
import io.github.groovist.app.core.AndroidRate
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import io.github.groovist.app.core.AudioFormat
import io.github.groovist.app.core.DeviceKind
import io.github.groovist.app.core.OutputDevice
import io.github.groovist.app.core.PlaybackState
import io.github.groovist.app.core.PlayerState
import io.github.groovist.app.core.SignalPath
import io.github.groovist.app.core.TagSource
import io.github.groovist.app.core.TrackDetails
import io.github.groovist.app.core.TrackTag
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext

/** “FLAC · 24-bit · 96 kHz”: the parts known; null if none is. */
@Composable
internal fun formatText(
    codec: String?,
    bits: UInt?,
    rate: UInt?,
): String? {
    val parts = mutableListOf<String>()
    codec?.let { parts += codecName(it) }
    bits?.let { parts += stringResource(R.string.format_bits, it.toInt()) }
    rate?.let { parts += stringResource(R.string.format_khz, khz(it)) }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

@Composable
private fun formatText(f: AudioFormat): String = formatText(f.codec, f.bitDepth, f.sampleRate) ?: stringResource(R.string.unknown)

/** "96", "44.1". */
internal fun khz(hz: UInt): String {
    val khz = hz.toInt() / 1000.0
    return if (khz % 1.0 == 0.0) khz.toInt().toString() else khz.toString()
}

@Composable
private fun codecName(codec: String): String =
    when (codec) {
        "flac" -> stringResource(R.string.codec_flac)
        "alac" -> stringResource(R.string.codec_alac)
        "pcm" -> stringResource(R.string.codec_pcm)
        "mp3" -> stringResource(R.string.codec_mp3)
        "aac" -> stringResource(R.string.codec_aac)
        "opus" -> stringResource(R.string.codec_opus)
        "vorbis" -> stringResource(R.string.codec_vorbis)
        else -> codec
    }

/** What's loading, then what came. */
private sealed interface Load<out T> {
    data object Loading : Load<Nothing>

    data object Gone : Load<Nothing>

    data class Got<T>(
        val value: T,
    ) : Load<T>
}

@Composable
private fun <T : Any> load(
    key: Any,
    fetch: () -> T?,
): Load<T> {
    val loaded by produceState<Load<T>>(Load.Loading, key) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    fetch()?.let { Load.Got(it) } ?: Load.Gone
                } catch (_: AppException) {
                    Load.Gone
                }
            }
    }
    return loaded
}

/**
 * A track's details (DET-1, DET-2): its file's facts and every tag, with the signal path on
 * top while it plays (DET-4). A tag opens its editor (MET-1).
 */
@Composable
fun TrackDetailsScreen(
    core: App,
    scanner: Scanner,
    id: Long,
    player: StateFlow<PlayerState?>?,
) {
    val details = load(id to LocalLibrary.current) { core.trackDetails(id)?.let { d -> core.trackTags(id)?.let { d to it } } }
    val path = signalPath(core, player) { it == id }
    var editing by remember { mutableStateOf<TrackTag?>(null) }
    editing?.let { tag ->
        TagEditor(
            fieldName(tag.field),
            joined(tag.values, isList(tag.field, tag.values.size)),
            isList(tag.field, tag.values.size),
            fileNote(tag),
            tag.source is TagSource.Library,
            blankSaves = true,
            dismiss = { editing = null },
            save = { values -> scanner.regroup { core.editTrack(id, tag.field, values) } },
            revert = { scanner.regroup { core.revertTrack(id, tag.field) } },
            typed = tag.field != COVER_FIELD,
        )
    }
    DetailsPage {
        when (details) {
            Load.Loading -> Unit
            Load.Gone -> Gone()
            is Load.Got -> {
                val (d, tags) = details.value
                BasicText(d.title, style = Type.title)
                Spacer(Modifier.height(Space.rowGap))
                path?.let {
                    SignalPathGroup(it)
                    Spacer(Modifier.height(Space.sectionGap))
                }
                FileGroup(d)
                TrackTagGroups(tags) { editing = it }
            }
        }
    }
}

/**
 * An album's formats (DET-3): what most tracks share, the ones that differ, and every track
 * (each opens its details); then its tags across the tracks, each editable for them all
 * (MET-1). The signal path sits on top while one of them plays.
 */
@Composable
fun AlbumDetailsScreen(
    core: App,
    scanner: Scanner,
    id: Long,
    player: StateFlow<PlayerState?>?,
    openTrack: (Long) -> Unit,
) {
    val loaded =
        load(id to LocalLibrary.current) {
            val title = core.albumPage(id)?.title
            val formats = core.albumFormats(id)
            val tags = core.albumTags(id)
            if (title != null && formats != null && tags != null) AlbumLoaded(title, formats, tags) else null
        }
    var editing by remember { mutableStateOf<AlbumTag?>(null) }
    editing?.let { tag ->
        TagEditor(
            fieldName(tag.field),
            joined(tag.values.orEmpty(), isList(tag.field, tag.values?.size ?: 0)),
            isList(tag.field, tag.values?.size ?: 0),
            albumNote(tag),
            tag.edited > 0u,
            blankSaves = tag.values != null,
            dismiss = { editing = null },
            save = { values -> scanner.regroup { core.editAlbum(id, tag.field, values) } },
            revert = { scanner.regroup { core.revertAlbum(id, tag.field) } },
            typed = tag.field != COVER_FIELD,
        )
    }
    val tracks =
        (loaded as? Load.Got)
            ?.value
            ?.formats
            ?.tracks
            .orEmpty()
            .map { it.id }
            .toSet()
    val path = signalPath(core, player) { it in tracks }
    DetailsPage {
        when (loaded) {
            Load.Loading -> Unit
            Load.Gone -> Gone()
            is Load.Got -> {
                BasicText(albumTitle(loaded.value.title), style = Type.title)
                Spacer(Modifier.height(Space.rowGap))
                path?.let {
                    SignalPathGroup(it)
                    Spacer(Modifier.height(Space.sectionGap))
                }
                FormatsGroup(loaded.value.formats, openTrack)
                AlbumTagGroups(loaded.value.tags) { editing = it }
            }
        }
    }
}

private class AlbumLoaded(
    val title: String,
    val formats: AlbumFormats,
    val tags: List<AlbumTag>,
)

@Composable
private fun DetailsPage(content: @Composable () -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) { content() }
}

@Composable
private fun Gone() {
    BasicText(stringResource(R.string.details_gone), style = Type.body.copy(color = Palette.secondary))
}

@Composable
private fun GroupTitle(text: String) {
    BasicText(text, style = Type.item.copy(color = accent))
}

@Composable
private fun FileGroup(d: TrackDetails) {
    val unknown = stringResource(R.string.unknown)
    GroupTitle(stringResource(R.string.details_file))
    SettingRow(stringResource(R.string.details_container), d.container?.let { containerName(it) } ?: unknown)
    SettingRow(stringResource(R.string.details_codec), d.format.codec?.let { codecName(it) } ?: unknown)
    SettingRow(
        stringResource(R.string.details_quality),
        when (d.lossless) {
            true -> stringResource(R.string.details_lossless)
            false -> stringResource(R.string.details_lossy)
            null -> unknown
        },
    )
    // Lossy codecs have no bit depth.
    d.format.bitDepth?.let { SettingRow(stringResource(R.string.details_bits), stringResource(R.string.format_bits, it.toInt())) }
    SettingRow(stringResource(R.string.details_rate), d.format.sampleRate?.let { stringResource(R.string.format_khz, khz(it)) } ?: unknown)
    SettingRow(stringResource(R.string.details_channels), d.channels?.let { channels(it) } ?: unknown)
    SettingRow(
        stringResource(R.string.details_bitrate),
        d.bitrate?.let { stringResource(R.string.details_kbps, ((it.toLong() + 500) / 1000).toInt()) } ?: unknown,
    )
    SettingRow(stringResource(R.string.details_length), trackLength(d.durationMs))
    SettingRow(stringResource(R.string.details_size), Formatter.formatFileSize(LocalContext.current, d.size.toLong()))
    SettingRow(stringResource(R.string.details_path), folderName(d.folder) + "/" + d.path)
}

@Composable
private fun FormatsGroup(
    f: AlbumFormats,
    openTrack: (Long) -> Unit,
) {
    val total = f.tracks.size
    val common = formatText(f.common)
    GroupTitle(stringResource(R.string.details_format))
    SettingRow(
        common,
        if (f.commonCount.toInt() == total) {
            pluralStringResource(R.plurals.details_all_tracks, total, total)
        } else {
            pluralStringResource(R.plurals.details_some_tracks, total, f.commonCount.toInt(), total)
        },
    )
    val differ = f.tracks.filter { it.differs }
    if (differ.isNotEmpty()) {
        Spacer(Modifier.height(Space.sectionGap))
        GroupTitle(stringResource(R.string.details_differ))
        for (t in differ) SettingRow(t.title, formatText(t.format)) { openTrack(t.id) }
    }
    Spacer(Modifier.height(Space.sectionGap))
    GroupTitle(stringResource(R.string.details_tracks))
    for (t in f.tracks) SettingRow(t.title, formatText(t.format)) { openTrack(t.id) }
}

/**
 * The playing track's signal path, while the track [mine] accepts plays; null otherwise.
 * Follows the player: a new track, stream or device gives a new path.
 */
@Composable
internal fun signalPath(
    core: App,
    player: StateFlow<PlayerState?>?,
    mine: (Long) -> Boolean,
): SignalPath? {
    val context = LocalContext.current
    val audio = remember { context.getSystemService(Context.AUDIO_SERVICE) as AudioManager }
    val playing by produceState<Pair<Long, io.github.groovist.app.core.StreamInfo>?>(null, player) {
        player
            ?.map { s ->
                val track =
                    s
                        ?.takeIf { it.state != PlaybackState.IDLE }
                        ?.index
                        ?.let { s.queue.getOrNull(it.toInt()) }
                        ?.track
                        ?.id
                val stream = s?.stream
                if (track != null && stream != null) track to stream else null
            }?.distinctUntilChanged()
            ?.collect { value = it }
    }
    val p = playing?.takeIf { mine(it.first) } ?: return null
    val path by produceState<SignalPath?>(null, p) {
        value =
            withContext(Dispatchers.IO) {
                runCatching { core.signalPath(p.first, p.second, p.second.deviceId?.let { outputDevice(audio, it) }) }.getOrNull()
            }
    }
    return path
}

/** What Android says about output device [id]. */
private fun outputDevice(
    audio: AudioManager,
    id: Int,
): OutputDevice? {
    val device = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).firstOrNull { it.id == id } ?: return null
    val kind = deviceKind(device.type)
    // The primary output's mixer rate: Android reports it for the phone's own outputs.
    val mixer =
        if (kind == DeviceKind.SPEAKER || kind == DeviceKind.WIRED) {
            audio.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE)?.toUIntOrNull()
        } else {
            null
        }
    // The phone's own outputs carry the phone's model as their name: not worth showing.
    val name =
        device.productName
            ?.toString()
            ?.let(::deviceName)
            ?.takeIf { kind != DeviceKind.SPEAKER && kind != DeviceKind.WIRED }
    return OutputDevice(kind, name, device.sampleRates.map { it.toUInt() }, mixer)
}

/** What kind of output an `AudioDeviceInfo` type is. */
internal fun deviceKind(type: Int): DeviceKind =
    when (type) {
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> DeviceKind.SPEAKER
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_LINE_ANALOG ->
            DeviceKind.WIRED
        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER,
        AudioDeviceInfo.TYPE_HEARING_AID,
        -> DeviceKind.BLUETOOTH
        AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_ACCESSORY -> DeviceKind.USB
        else -> DeviceKind.OTHER
    }

/**
 * A device's product name as shown after its kind. Android names USB audio cards
 * "USB-Audio - <card>": the prefix repeats the kind. Null if nothing is left.
 */
internal fun deviceName(product: String): String? = product.removePrefix("USB-Audio - ").trim().ifEmpty { null }

@Composable
private fun SignalPathGroup(p: SignalPath) {
    val unknown = stringResource(R.string.unknown)
    GroupTitle(stringResource(R.string.signal_path))
    SettingRow(stringResource(R.string.signal_file), formatText(p.file))
    SettingRow(
        stringResource(R.string.signal_decoded),
        stringResource(R.string.signal_decoded_value, khz(p.decodedRate), channels(p.decodedChannels)),
    )
    SettingRow(
        stringResource(R.string.signal_app),
        p.appResampledTo?.let { stringResource(R.string.signal_app_resampled, khz(it), khz(p.decodedRate)) }
            ?: stringResource(R.string.signal_app_kept),
    )
    val mixed =
        when (p.mixed) {
            true -> stringResource(R.string.signal_mixed)
            false -> stringResource(R.string.signal_not_mixed)
            null -> stringResource(R.string.signal_mixed_unknown)
        }
    SettingRow(stringResource(R.string.signal_android), "$mixed · ${androidRate(p) ?: stringResource(R.string.signal_rate_unknown)}")
    SettingRow(stringResource(R.string.signal_output), p.device?.let { device(it) } ?: unknown)
}

/** What Android does to the rate; null if unknown. */
@Composable
private fun androidRate(p: SignalPath): String? =
    when (val r = p.androidRate) {
        AndroidRate.Kept -> stringResource(R.string.signal_rate_kept, khz(p.outputRate))
        is AndroidRate.Resampled ->
            r.rate?.let { stringResource(R.string.signal_rate_to, khz(it)) }
                ?: stringResource(R.string.signal_rate_changed)
        AndroidRate.Unknown -> null
    }

/** "usb audio · Studio 24c". */
@Composable
private fun device(device: OutputDevice): String {
    val kind =
        when (device.kind) {
            DeviceKind.SPEAKER -> stringResource(R.string.device_speaker)
            DeviceKind.WIRED -> stringResource(R.string.device_wired)
            DeviceKind.BLUETOOTH -> stringResource(R.string.device_bluetooth)
            DeviceKind.USB -> stringResource(R.string.device_usb)
            DeviceKind.OTHER -> stringResource(R.string.device_other)
        }
    return device.name?.let { "$kind · $it" } ?: kind
}

/**
 * The signal path on one line, for now playing: the rate as it reaches the output, then
 * the output ("resampled to 48 kHz · usb audio · Studio 24c"). What isn't known is left out.
 */
@Composable
internal fun signalLine(p: SignalPath): String? {
    val rate = p.appResampledTo?.let { stringResource(R.string.signal_rate_to, khz(it)) } ?: androidRate(p)
    return listOfNotNull(rate, p.device?.let { device(it) }).takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

@Composable
private fun channels(n: UInt): String =
    when (n.toInt()) {
        1 -> stringResource(R.string.channels_mono)
        2 -> stringResource(R.string.channels_stereo)
        else -> pluralStringResource(R.plurals.channels_count, n.toInt(), n.toInt())
    }

@Composable
private fun containerName(c: String): String =
    when (c) {
        "flac" -> stringResource(R.string.container_flac)
        "wav" -> stringResource(R.string.container_wav)
        "aiff" -> stringResource(R.string.container_aiff)
        "mp4" -> stringResource(R.string.container_mp4)
        "mp3" -> stringResource(R.string.container_mp3)
        "adts" -> stringResource(R.string.container_adts)
        "ogg" -> stringResource(R.string.container_ogg)
        else -> c
    }
