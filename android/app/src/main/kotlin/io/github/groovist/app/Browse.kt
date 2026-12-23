// SPDX-License-Identifier: MIT
@file:OptIn(UnstableApi::class)

package io.github.groovist.app

import android.net.Uri
import android.os.Bundle
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaConstants
import io.github.groovist.app.core.AlbumSort
import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.App
import io.github.groovist.app.core.ArtistRow
import io.github.groovist.app.core.PlaylistEntry
import io.github.groovist.app.core.PlaylistRow
import io.github.groovist.app.core.QueueBlock
import io.github.groovist.app.core.QueueBlockKind
import io.github.groovist.app.core.SearchResults
import io.github.groovist.app.core.TrackHit
import java.io.File
import java.text.BreakIterator

const val ROOT_ID = "root"
const val ALBUMS_ID = "albums"
const val ARTISTS_ID = "artists"
const val PLAYLISTS_ID = "playlists"
const val QUEUE_ID = "queue"
private const val ARTIST_PREFIX = "artist:"

/** The most of a name a car's subtitle shows before what follows it (AUT-5). */
internal const val NAME_MAX = 30

/**
 * [name], cut to [NAME_MAX] characters with an ellipsis. Characters as people see them
 * (grapheme clusters): an emoji, a flag or an accented letter is one, never cut inside (AUT-5).
 */
internal fun capped(name: String): String {
    val chars = BreakIterator.getCharacterInstance().apply { setText(name) }
    var end = 0
    repeat(NAME_MAX) {
        val next = chars.next()
        if (next == BreakIterator.DONE) return name
        if (it < NAME_MAX - 1) end = next
    }
    // Exactly NAME_MAX characters: it fits.
    if (chars.next() == BreakIterator.DONE) return name
    return name.substring(0, end).trimEnd() + "…"
}

/** What the car's browse tree reads from the library ([App]; a fake in tests). Blocking. */
interface BrowseSource {
    /** Every album, newest first. */
    fun albums(): List<AlbumTile>

    fun artists(): List<ArtistRow>

    /** Artist [id]'s albums, oldest first; null if there's no such artist. */
    fun artistAlbums(id: Long): List<AlbumTile>?

    /** Album [id] and its tracks; null if it's gone. */
    fun album(id: Long): BrowseAlbum?

    fun playlists(): List<PlaylistRow>

    /** Playlist [id]'s name and entries; null if it's gone. */
    fun playlist(id: Long): Pair<String, List<PlaylistEntry>>?

    /** The queue's blocks, the current one first. */
    fun queue(): List<QueueBlock>

    fun search(query: String): SearchResults
}

/** An album as the car shows it: its tile and its tracks (id, title, artist). */
data class BrowseAlbum(
    val tile: AlbumTile,
    val tracks: List<Triple<Long, String, String>>,
)

fun App.browseSource() =
    object : BrowseSource {
        override fun albums() = albums(AlbumSort.YEAR, false).flatMap { it.albums }

        override fun artists(): List<ArtistRow> = this@browseSource.artists()

        override fun artistAlbums(id: Long) = artistPage(id, true)?.sections?.flatMap { it.albums }

        override fun album(id: Long): BrowseAlbum? {
            val page = albumPage(id) ?: return null
            val tile = AlbumTile(page.id, page.title, page.artist, page.year, page.coverPath, page.tracks.size.toUInt(), page.durationMs)
            return BrowseAlbum(tile, page.tracks.map { Triple(it.id, it.title, it.artist ?: page.artist) })
        }

        override fun playlists(): List<PlaylistRow> = this@browseSource.playlists()

        override fun playlist(id: Long) = playlistPage(id)?.let { it.name to it.entries }

        override fun queue() = queueView().blocks

        override fun search(query: String): SearchResults = this@browseSource.search(query)
    }

/**
 * Android Auto's browse tree (AUT-2 to AUT-8): root → `albums`, `artists`, `playlists`,
 * `queue`. Albums are a grid, playable (the whole album) and browsable (its tracks, each
 * playing the album from there); playlists play whole or from an entry. Items play by their
 * media ids, [PlayRequest]s that Rust resolves, so a car asking by id alone gets the same
 * thing ([item]).
 */
class BrowseTree(
    private val source: BrowseSource,
    /** The app's package, for artwork URIs ([ArtworkProvider]); null: no artwork (tests). */
    private val packageName: String?,
    /** A plurals resource's text for a count (resource, count). */
    private val quantity: (Int, Int) -> String,
    /** A string resource's text, formatted with the arguments. */
    private val format: (Int, Array<out Any>) -> String,
) {
    private fun text(
        id: Int,
        vararg args: Any,
    ): String = format(id, args)

    fun root(): MediaItem = folder(ROOT_ID, "", null)

    /** The children of [parentId]; null if there's no such node. */
    fun children(parentId: String): List<MediaItem>? =
        when (parentId) {
            ROOT_ID ->
                listOf(
                    folder(ALBUMS_ID, text(R.string.pivot_albums), grid = true),
                    folder(ARTISTS_ID, text(R.string.pivot_artists)),
                    folder(PLAYLISTS_ID, text(R.string.pivot_playlists)),
                    folder(QUEUE_ID, text(R.string.now_playing_queue)),
                )
            ALBUMS_ID -> source.albums().map(::album)
            ARTISTS_ID -> source.artists().map(::artist)
            PLAYLISTS_ID -> source.playlists().map(::playlist)
            QUEUE_ID -> source.queue().map(::queueBlock)
            else -> nested(parentId)
        }

    private fun nested(parentId: String): List<MediaItem>? {
        artistOf(parentId)?.let { id -> return source.artistAlbums(id)?.map(::album) }
        return when (val request = parsePlayRequest(parentId)) {
            is PlayRequest.Album ->
                if (request.track != null) {
                    null
                } else {
                    source.album(request.album)?.let { a -> a.tracks.map { track(a.tile, it.first, it.second, it.third) } }
                }
            is PlayRequest.Playlist ->
                if (request.entry != null) {
                    null
                } else {
                    source
                        .playlist(request.playlist)
                        ?.second
                        ?.filterNot { it.missing }
                        ?.map { entry(request.playlist, it) }
                }
            else -> null
        }
    }

    /** The search's results (AUT-7): albums, then artists, then tracks; empty if none match. */
    fun search(query: String): List<MediaItem> {
        if (query.isBlank()) return emptyList()
        val found = source.search(query)
        return found.albums.map(::album) + found.artists.map(::artist) + found.tracks.map(::hit)
    }

    /** The item [mediaId] names, rebuilt from the library with its titles and artwork (AUT-8). */
    fun item(mediaId: String): MediaItem? {
        if (mediaId == ROOT_ID) return root()
        children(ROOT_ID)?.firstOrNull { it.mediaId == mediaId }?.let { return it }
        artistOf(mediaId)?.let { id -> return source.artists().firstOrNull { it.id == id }?.let(::artist) }
        return when (val request = parsePlayRequest(mediaId)) {
            is PlayRequest.Album -> {
                val a = source.album(request.album) ?: return null
                val t = request.track ?: return album(a.tile)
                a.tracks.firstOrNull { it.first == t }?.let { track(a.tile, it.first, it.second, it.third) }
            }
            is PlayRequest.Playlist -> {
                val e = request.entry ?: return source.playlists().firstOrNull { it.id == request.playlist }?.let(::playlist)
                source
                    .playlist(request.playlist)
                    ?.second
                    ?.firstOrNull { it.id == e && !it.missing }
                    ?.let { entry(request.playlist, it) }
            }
            is PlayRequest.QueueBlock -> source.queue().firstOrNull { it.id.toLong() == request.block }?.let(::queueBlock)
            else -> null
        }
    }

    /** “artist · 1973” (AUT-5): the name cut so the year always shows. */
    private fun pair(
        first: String,
        second: String?,
    ): String =
        listOf(capped(first), second.orEmpty())
            .filter { it.isNotEmpty() }
            .joinToString(text(R.string.browse_separator))

    private fun album(a: AlbumTile): MediaItem =
        leaf(
            PlayRequest.Album(a.id, null).mediaId(),
            a.title.ifEmpty { text(R.string.album_unknown) },
            pair(a.artist.ifEmpty { text(R.string.header_unknown_artist) }, a.year?.toString()),
            a.coverPath,
            browsable = true,
            type = MediaMetadata.MEDIA_TYPE_ALBUM,
        ) { setArtist(a.artist).setAlbumTitle(a.title) }

    private fun track(
        album: AlbumTile,
        id: Long,
        title: String,
        artist: String,
    ): MediaItem =
        leaf(
            PlayRequest.Album(album.id, id).mediaId(),
            title,
            capped(artist),
            album.coverPath,
            type = MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(artist).setAlbumTitle(album.title) }

    private fun hit(t: TrackHit): MediaItem =
        leaf(
            PlayRequest.Album(t.albumId, t.id).mediaId(),
            t.title,
            pair(t.artist.ifEmpty { text(R.string.header_unknown_artist) }, t.albumTitle),
            t.coverPath,
            type = MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(t.artist).setAlbumTitle(t.albumTitle) }

    private fun artist(a: ArtistRow): MediaItem {
        val count = a.albumCount.toInt()
        return folder(
            ARTIST_PREFIX + a.id,
            a.name.ifEmpty { text(R.string.header_unknown_artist) },
            quantity(R.plurals.artist_albums, count),
            a.imagePath ?: a.coverPaths.firstOrNull(),
            grid = true,
            type = MediaMetadata.MEDIA_TYPE_ARTIST,
        )
    }

    private fun playlist(p: PlaylistRow): MediaItem =
        leaf(
            PlayRequest.Playlist(p.id, null).mediaId(),
            p.name,
            quantity(R.plurals.playlist_items, p.items.toInt()),
            p.coverPaths.firstOrNull(),
            browsable = true,
            type = MediaMetadata.MEDIA_TYPE_PLAYLIST,
        )

    private fun entry(
        playlist: Long,
        e: PlaylistEntry,
    ): MediaItem =
        leaf(
            PlayRequest.Playlist(playlist, e.id).mediaId(),
            e.title.ifEmpty { text(R.string.album_unknown) },
            if (e.isAlbum) pair(e.artist, e.year?.toString()) else pair(e.artist, e.album),
            e.coverPath,
            type = if (e.isAlbum) MediaMetadata.MEDIA_TYPE_ALBUM else MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(e.artist) }

    /** A queued block, as the queue screen shows it; playing it skips there. */
    private fun queueBlock(b: QueueBlock): MediaItem {
        val playlist = text(R.string.queue_playlist)
        val (title, who) =
            when (b.kind) {
                QueueBlockKind.ALBUM -> b.title.ifEmpty { text(R.string.album_unknown) } to b.artist
                QueueBlockKind.SHUFFLE -> text(R.string.queue_shuffle) to b.title.ifEmpty { text(R.string.queue_all_songs) }
                QueueBlockKind.PLAYLIST -> b.title.ifEmpty { playlist } to playlist
                QueueBlockKind.TRACK -> b.title to b.artist
            }
        val count =
            if (b.kind == QueueBlockKind.TRACK) text(R.string.queue_song) else quantity(R.plurals.album_tracks, b.trackCount.toInt())
        return leaf(
            PlayRequest.QueueBlock(b.id.toLong()).mediaId(),
            title,
            pair(who, count),
            b.coverPaths.firstOrNull(),
            type = MediaMetadata.MEDIA_TYPE_MIXED,
        )
    }

    private fun leaf(
        id: String,
        title: String,
        subtitle: String?,
        cover: String?,
        browsable: Boolean = false,
        type: Int,
        more: MediaMetadata.Builder.() -> MediaMetadata.Builder = { this },
    ): MediaItem =
        MediaItem
            .Builder()
            .setMediaId(id)
            .setMediaMetadata(
                MediaMetadata
                    .Builder()
                    .setTitle(title)
                    // With a display title, Android Auto takes the subtitle as given; without
                    // one, it makes its lines from the title, artist and album.
                    .setDisplayTitle(title)
                    .setSubtitle(subtitle)
                    .setIsPlayable(true)
                    .setIsBrowsable(browsable)
                    .setMediaType(type)
                    .also { b -> artwork(cover)?.let(b::setArtworkUri) }
                    .more()
                    .build(),
            ).build()

    private fun folder(
        id: String,
        title: String,
        subtitle: String? = null,
        cover: String? = null,
        grid: Boolean = false,
        type: Int = MediaMetadata.MEDIA_TYPE_FOLDER_MIXED,
    ): MediaItem =
        MediaItem
            .Builder()
            .setMediaId(id)
            .setMediaMetadata(
                MediaMetadata
                    .Builder()
                    .setTitle(title)
                    .setDisplayTitle(title)
                    .setSubtitle(subtitle)
                    .setIsPlayable(false)
                    .setIsBrowsable(true)
                    .setMediaType(type)
                    .also { b -> artwork(cover)?.let(b::setArtworkUri) }
                    .also { b -> if (grid) b.setExtras(GRID) }
                    .build(),
            ).build()

    /** Where a browser reads the thumbnail at [path] ([ArtworkProvider]); null without one. */
    private fun artwork(path: String?): Uri? {
        val pkg = packageName ?: return null
        return path?.let { artworkUri(pkg, File(it).name) }
    }

    companion object {
        /** A folder whose children show as a grid, albums as they are on the phone (AUT-3). */
        private val GRID =
            Bundle().apply {
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
            }

        private fun artistOf(id: String): Long? = if (id.startsWith(ARTIST_PREFIX)) id.removePrefix(ARTIST_PREFIX).toLongOrNull() else null
    }
}

/** One page of a browse list or search result; all of it for a page size of 0 or less. */
internal fun <T> pageOf(
    all: List<T>,
    page: Int,
    pageSize: Int,
): List<T> {
    // Long: a browser's page × size can overflow an Int.
    val from = page.toLong() * pageSize
    return when {
        pageSize <= 0 -> all
        from >= all.size -> emptyList()
        else -> all.subList(from.toInt(), minOf(all.size.toLong(), from + pageSize).toInt())
    }
}
