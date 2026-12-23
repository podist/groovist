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
import io.github.groovist.app.core.TagGroup
import io.github.groovist.app.core.TagSource
import io.github.groovist.app.core.TrackTag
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
        else -> field.lowercase()
    }

/** A field's values on one line, or `none`. */
@Composable
private fun valuesText(values: List<String>): String =
    if (values.isEmpty()) {
        stringResource(R.string.tag_none)
    } else {
        values.joinToString(stringResource(R.string.tag_separator))
    }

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
            val text = valuesText(tag.values)
            val value =
                when (tag.source) {
                    is TagSource.Library -> stringResource(R.string.tag_edited, text)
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
            val text = tag.values?.let { valuesText(it) } ?: pluralStringResource(R.plurals.tag_values, n, n)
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
            if (s.file.isEmpty()) {
                stringResource(R.string.tag_not_in_file)
            } else {
                stringResource(R.string.tag_in_file, valuesText(s.file))
            }
        TagSource.Path -> stringResource(R.string.tag_path_note)
        TagSource.File -> null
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
 * it does nothing. [save] and [revert] return false if they failed; the editor then stays
 * open and says so.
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
    save: suspend (List<String>) -> Boolean,
    revert: suspend () -> Boolean,
) {
    var text by remember { mutableStateOf(initial) }
    var failed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val scope = rememberCoroutineScope()
    val run = { action: suspend () -> Boolean ->
        if (!busy) {
            busy = true
            scope.launch {
                if (action()) dismiss() else failed = true
                busy = false
            }
        }
    }
    val done = {
        val values = parseValues(text, list)
        if (values.isNotEmpty() || blankSaves) run { save(values) }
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
            LineField(
                text,
                { text = it },
                Modifier.focusRequester(focus),
                maxLines = if (multiline) EDITOR_LINES else 1,
                keyboardOptions = KeyboardOptions(imeAction = if (multiline) ImeAction.Default else ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { done() }),
            )
            note?.let {
                BasicText(it, style = Type.body.copy(color = Palette.secondary), modifier = Modifier.padding(top = 8.dp))
            }
            if (failed) {
                BasicText(
                    stringResource(R.string.tag_failed),
                    style = Type.body.copy(color = accent),
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
            Spacer(Modifier.height(Space.rowGap))
            Action(stringResource(R.string.action_save), onClick = done)
            if (edited) Action(stringResource(R.string.action_revert), onClick = { run(revert) })
            Action(stringResource(R.string.action_cancel), onClick = dismiss)
        }
    }
}
