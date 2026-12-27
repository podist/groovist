// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** A library or the typeface, with its licence (an SPDX expression) and the texts to show. */
internal class Licensed(
    val name: String,
    val version: String,
    val licence: String,
    val font: Boolean,
    val texts: List<String>,
)

/**
 * What the build lists in assets/licences (OSS-1): the bindings module's Rust crates and the
 * app's Maven libraries and typeface. The typeface first, then the libraries by name.
 */
private object LicenceList {
    private var loaded: List<Licensed>? = null

    @Synchronized
    fun get(context: Context): List<Licensed> =
        loaded ?: listOf("android.json", "rust.json")
            .flatMap { file ->
                val json =
                    JSONObject(
                        context.assets
                            .open("licences/$file")
                            .bufferedReader()
                            .use { it.readText() },
                    )
                val texts = json.getJSONArray("texts")
                val libraries = json.getJSONArray("libraries")
                (0 until libraries.length()).map { i ->
                    val library = libraries.getJSONObject(i)
                    val indices = library.getJSONArray("texts")
                    Licensed(
                        library.getString("name"),
                        library.getString("version"),
                        library.getString("licence"),
                        library.optString("kind") == "font",
                        (0 until indices.length()).map { texts.getString(indices.getInt(it)) },
                    )
                }
            }.sortedWith(compareBy({ !it.font }, { it.name.lowercase() }))
            .also { loaded = it }
}

@Composable
private fun licenceList(): List<Licensed>? {
    val context = LocalContext.current
    val list by produceState<List<Licensed>?>(null) {
        value = withContext(Dispatchers.IO) { LicenceList.get(context.applicationContext) }
    }
    return list
}

/** The data groovist uses and where its licence comes from: name and value strings. */
private val DATA =
    listOf(
        R.string.data_musicbrainz to R.string.data_musicbrainz_value,
        R.string.data_cover_art_archive to R.string.data_cover_art_archive_value,
        R.string.data_wikidata to R.string.data_wikidata_value,
        R.string.data_wikipedia to R.string.data_wikipedia_value,
        R.string.data_commons to R.string.data_commons_value,
        R.string.data_lrclib to R.string.data_lrclib_value,
    )

/** Settings › about › licences (OSS-1): the data, the typeface and every library, each with its licence. */
@Composable
internal fun LicencesScreen(open: (Int) -> Unit) {
    val list = licenceList()
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        item {
            BasicText(stringResource(R.string.licences), style = Type.title)
            Spacer(Modifier.height(Space.rowGap))
            BasicText(stringResource(R.string.licences_intro), style = Type.body)
            Spacer(Modifier.height(Space.sectionGap))
            SectionTitle(stringResource(R.string.licences_data))
            for ((name, value) in DATA) SettingRow(stringResource(name), stringResource(value))
        }
        val shown = list ?: return@LazyColumn
        itemsIndexed(shown) { i, library ->
            if (i == 0 || library.font != shown[i - 1].font) {
                Spacer(Modifier.height(Space.sectionGap))
                SectionTitle(stringResource(if (library.font) R.string.licences_typeface else R.string.licences_libraries))
            }
            SettingRow(library.name, stringResource(R.string.licence_line, library.version, library.licence)) { open(i) }
        }
    }
}

/** One library's licence texts, as it ships them (or the standard text, when it ships none). */
@Composable
internal fun LicenceScreen(index: Int) {
    val library = licenceList()?.getOrNull(index)
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        if (library == null) return@LazyColumn
        item {
            BasicText(library.name, style = Type.title)
            BasicText(
                stringResource(R.string.licence_line, library.version, library.licence),
                style = Type.body.copy(color = Palette.secondary),
            )
        }
        // One item a text: a long one is still one block, but they're each at most tens of KB.
        for (text in library.texts) {
            item {
                Spacer(Modifier.height(Space.sectionGap))
                BasicText(reflow(text), style = Type.body)
            }
        }
    }
}

/** A list item's start: a bullet, or a number or letter with a dot or in brackets. */
private val LIST_ITEM = Regex("""^([-*•]|\(?[0-9a-zA-Z]{1,3}[.)])\s""")

/**
 * A licence text wrapped for a phone: its hard line breaks (at about 80 columns) joined
 * within each paragraph, keeping blank lines between paragraphs and each list item on a line
 * of its own.
 */
internal fun reflow(text: String): String =
    text
        .replace("\r\n", "\n")
        .split(Regex("\n\\s*\n"))
        .joinToString("\n\n") { paragraph ->
            paragraph
                .lines()
                .map { it.trim() }
                .filter { it.isNotEmpty() }
                .fold("") { joined, line ->
                    when {
                        joined.isEmpty() -> line
                        LIST_ITEM.containsMatchIn(line) -> "$joined\n$line"
                        else -> "$joined $line"
                    }
                }
        }.trim()
