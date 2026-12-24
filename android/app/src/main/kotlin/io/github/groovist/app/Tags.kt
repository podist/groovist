// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumTag
import io.github.groovist.app.core.FileWrites
import io.github.groovist.app.core.TagGroup
import io.github.groovist.app.core.TagSource
import io.github.groovist.app.core.TrackTag
import io.github.groovist.app.core.WriteFailure
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The details' groups of tags (DET-2), in order, each under its title. */
private val GROUPS = listOf(TagGroup.TAGS, TagGroup.MUSIC_BRAINZ, TagGroup.REPLAY_GAIN)

@Composable
private fun groupTitle(group: TagGroup): String =
    stringResource(
        when (group) {
            TagGroup.TAGS -> R.string.details_tags
            TagGroup.MUSIC_BRAINZ -> R.string.details_musicbrainz
            TagGroup.REPLAY_GAIN -> R.string.details_replaygain
        },
    )

/** A field's name as shown: the common ones in words, any other as its tag name. */
@Composable
internal fun fieldName(field: String): String =
    when (field) {
        "TITLE" -> stringResource(R.string.tag_title)
        "ARTIST" -> stringResource(R.string.tag_artist)
        "ALBUM" -> stringResource(R.string.tag_album)
        "ALBUMARTIST" -> stringResource(R.string.tag_album_artist)
        "TRACKNUMBER" -> stringResource(R.string.tag_track)
        "DISCNUMBER" -> stringResource(R.string.tag_disc)
        "DATE" -> stringResource(R.string.tag_date)
        "GENRE" -> stringResource(R.string.tag_genre)
        "UNSYNCEDLYRICS", "LYRICS" -> stringResource(R.string.tag_lyrics)
        "ALBUMARTISTSORT" -> stringResource(R.string.tag_album_artist_sort)
        "ARTISTSORT" -> stringResource(R.string.tag_artist_sort)
        "ORIGINALDATE" -> stringResource(R.string.tag_original_date)
        "RELEASETYPE" -> stringResource(R.string.tag_release_type)
        "COMPILATION" -> stringResource(R.string.tag_compilation)
        COVER_FIELD -> stringResource(R.string.tag_cover)
        "MUSICBRAINZ_ALBUMID" -> stringResource(R.string.tag_mb_release)
        "MUSICBRAINZ_RELEASEGROUPID" -> stringResource(R.string.tag_mb_release_group)
        "MUSICBRAINZ_ALBUMARTISTID" -> stringResource(R.string.tag_mb_album_artist)
        "MUSICBRAINZ_ARTISTID" -> stringResource(R.string.tag_mb_artist)
        "MUSICBRAINZ_TRACKID" -> stringResource(R.string.tag_mb_recording)
        "MUSICBRAINZ_RELEASETRACKID" -> stringResource(R.string.tag_mb_track)
        else -> field.lowercase()
    }

/** A field's values on one line, or `none`. */
@Composable
private fun valuesText(
    values: List<String>,
    field: String,
): String =
    when {
        values.isEmpty() -> stringResource(R.string.tag_none)
        // A cover's value names its image: shown as what it is.
        field == COVER_FIELD -> stringResource(R.string.tag_cover_value)
        else -> values.joinToString(stringResource(R.string.tag_separator))
    }

/** The field a cover edit is (MET-6): its value names an image, so it isn't typed in. */
internal const val COVER_FIELD = "~COVER"

/** Fields that commonly hold several values: their editor splits at `;`. */
private val LIST_FIELDS =
    setOf("ARTIST", "ARTISTS", "ALBUMARTIST", "GENRE", "COMPOSER", "LYRICIST", "PERFORMER", "CONDUCTOR", "ARRANGER", "PRODUCER")

/** Whether [field]'s editor splits values at `;`: a list field, or one holding several. */
internal fun isList(
    field: String,
    values: Int,
): Boolean = field in LIST_FIELDS || values > 1

/**
 * What the editor holds, as values: for a list, split at `;`; otherwise one value, line
 * breaks kept (lyrics, a comment). Blanks dropped.
 */
internal fun parseValues(
    text: String,
    list: Boolean,
): List<String> = (if (list) text.split(';') else listOf(text)).map { it.trim() }.filter { it.isNotEmpty() }

/** Rows show this many lines of a value. */
private const val ROW_LINES = 3

/** How long a save runs before the editor says it's writing to the files. */
private const val SLOW_SAVE_MS = 300L

/** A value with line breaks gets this many lines in the editor, scrolling past them. */
private const val EDITOR_LINES = 8

/** Values as the editor first holds them: a list's joined at `;`, else the one value. */
@Composable
internal fun joined(
    values: List<String>,
    list: Boolean,
): String = if (list) values.joinToString(stringResource(R.string.tag_separator)) else values.firstOrNull().orEmpty()

/** A track's tags, MusicBrainz IDs and ReplayGain values, each row opening [edit]. */
@Composable
internal fun TrackTagGroups(
    tags: List<TrackTag>,
    edit: (TrackTag) -> Unit,
) {
    for (group in GROUPS) {
        val rows = tags.filter { it.group == group }
        if (rows.isEmpty()) continue
        Spacer(Modifier.height(Space.sectionGap))
        BasicText(groupTitle(group), style = Type.item.copy(color = accent))
        for (tag in rows) {
            val text = valuesText(tag.values, tag.field)
            val value =
                when (val s = tag.source) {
                    is TagSource.Library ->
                        stringResource(if (s.written) R.string.tag_edited_written else R.string.tag_edited, text)
                    TagSource.Path -> stringResource(R.string.tag_from_path, text)
                    TagSource.File -> text
                }
            SettingRow(fieldName(tag.field), value, ROW_LINES) { edit(tag) }
        }
    }
}

/** An album's fields across its tracks, each row opening [edit]. */
@Composable
internal fun AlbumTagGroups(
    tags: List<AlbumTag>,
    edit: (AlbumTag) -> Unit,
) {
    for (group in GROUPS) {
        val rows = tags.filter { it.group == group }
        if (rows.isEmpty()) continue
        Spacer(Modifier.height(Space.sectionGap))
        BasicText(groupTitle(group), style = Type.item.copy(color = accent))
        for (tag in rows) {
            val n = tag.distinct.toInt()
            val text = tag.values?.let { valuesText(it, tag.field) } ?: pluralStringResource(R.plurals.tag_values, n, n)
            val value = if (tag.edited > 0u) stringResource(R.string.tag_edited, text) else text
            SettingRow(fieldName(tag.field), value, ROW_LINES) { edit(tag) }
        }
    }
}

/** The track's file value under an edited field: what a revert gives back. */
@Composable
internal fun fileNote(tag: TrackTag): String? =
    when (val s = tag.source) {
        is TagSource.Library ->
            when {
                s.written && s.file.isEmpty() -> stringResource(R.string.tag_written_none)
                s.written -> stringResource(R.string.tag_written, valuesText(s.file, tag.field))
                s.file.isEmpty() -> stringResource(R.string.tag_not_in_file)
                else -> stringResource(R.string.tag_in_file, valuesText(s.file, tag.field))
            }
        TagSource.Path -> stringResource(R.string.tag_path_note)
        TagSource.File -> null
    }

/** Files an edit, or a revert, couldn't be written to. */
internal data class Unwritten(
    val reverting: Boolean,
    val writes: FileWrites,
)

/** What went wrong writing to the files: how many, and why the first one. */
@Composable
internal fun unwrittenText(u: Unwritten): String {
    val n = u.writes.failed.toInt()
    val what =
        pluralStringResource(if (u.reverting) R.plurals.tag_revert_unwritten else R.plurals.tag_unwritten, n, n)
    val why =
        when (u.writes.reason) {
            WriteFailure.ACCESS -> R.string.write_access
            WriteFailure.UNSUPPORTED -> R.string.write_unsupported
            WriteFailure.CHECK -> R.string.write_check
            WriteFailure.UNTAGGED -> R.string.write_untagged
            WriteFailure.DAMAGED -> R.string.write_damaged
            WriteFailure.OTHER, null -> R.string.write_other
        }
    return stringResource(R.string.tag_unwritten_why, what, stringResource(why))
}

/** What an album-wide edit replaces, under the field. */
@Composable
internal fun albumNote(tag: AlbumTag): String? {
    val parts =
        listOfNotNull(
            tag.distinct
                .toInt()
                .takeIf { tag.values == null }
                ?.let { pluralStringResource(R.plurals.tag_replaces, it, it) },
            tag.edited
                .toInt()
                .takeIf { it > 0 }
                ?.let { pluralStringResource(R.plurals.tag_edited_tracks, it, it) },
        )
    return parts.takeIf { it.isNotEmpty() }?.joinToString(stringResource(R.string.browse_separator))
}

/**
 * Edits one field (MET-1): [name], a line field holding [initial] (for a [list], values
 * separated by `;`; several lines if it has line breaks), [note] under it, then `save`,
 * `revert` when [edited], and `cancel`. Blank, `save` removes the field, unless not
 * [blankSaves] (an album's field its tracks differ in: blank would wipe every value), where
 * it does nothing. [save] and [revert] return null if they failed, or how writing to the
 * files went (MET-3); if either failed, the editor stays open and says so. Saving again
 * tries the files again.
 */
@Composable
internal fun TagEditor(
    name: String,
    initial: String,
    list: Boolean,
    note: String?,
    edited: Boolean,
    blankSaves: Boolean,
    dismiss: () -> Unit,
    save: suspend (List<String>) -> FileWrites?,
    revert: suspend () -> FileWrites?,
    // A cover can't be typed in: only reverted.
    typed: Boolean = true,
) {
    var text by remember { mutableStateOf(initial) }
    var failed by remember { mutableStateOf(false) }
    var unwritten by remember { mutableStateOf<Unwritten?>(null) }
    var busy by remember { mutableStateOf(false) }
    // Said only if it takes a moment: files are being written, with playback paused.
    var slow by remember { mutableStateOf(false) }
    LaunchedEffect(busy) {
        slow = false
        if (busy) {
            delay(SLOW_SAVE_MS)
            slow = true
        }
    }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (typed) focus.requestFocus() }
    val scope = rememberCoroutineScope()
    val run = { reverting: Boolean, action: suspend () -> FileWrites? ->
        if (!busy) {
            busy = true
            scope.launch {
                val writes = action()
                failed = writes == null
                unwritten = writes?.takeIf { it.failed > 0u }?.let { Unwritten(reverting, it) }
                if (writes != null && unwritten == null) dismiss()
                busy = false
            }
        }
    }
    val done = {
        val values = parseValues(text, list)
        if (values.isNotEmpty() || blankSaves) run(false) { save(values) }
    }
    val multiline = '\n' in initial
    FullScreen(dismiss) {
        Column(
            Modifier
                .fillMaxSize()
                .background(Palette.background)
                .padding(horizontal = Space.margin, vertical = 20.dp),
        ) {
            BasicText(name, style = Type.title, modifier = Modifier.padding(bottom = Space.rowGap))
            if (typed) {
                LineField(
                    text,
                    { text = it },
                    name,
                    Modifier.focusRequester(focus),
                    maxLines = if (multiline) EDITOR_LINES else 1,
                    keyboardOptions = KeyboardOptions(imeAction = if (multiline) ImeAction.Default else ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { done() }),
                )
            }
            note?.let {
                BasicText(it, style = Type.body.copy(color = Palette.secondary), modifier = Modifier.padding(top = 8.dp))
            }
            val problem =
                when {
                    busy && slow -> stringResource(R.string.tag_writing)
                    failed -> stringResource(R.string.tag_failed)
                    else -> unwritten?.let { unwrittenText(it) }
                }
            problem?.let {
                BasicText(
                    it,
                    style = Type.body.copy(color = accent),
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
            Spacer(Modifier.height(Space.rowGap))
            if (typed) Action(stringResource(R.string.action_save), onClick = done)
            if (edited) Action(stringResource(R.string.action_revert), onClick = { run(true, revert) })
            Action(stringResource(R.string.action_cancel), onClick = dismiss)
        }
    }
}
