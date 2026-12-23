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

/** Folders, not played: an album or playlist opens to its actions and contents. */
private const val ALBUM_PREFIX = "album:"
private const val PLAYLIST_PREFIX = "list:"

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
 * `queue`. Android Auto plays anything playable when tapped, so albums and playlists are
 * folders: inside, `play`, `play next` and `add to queue` first, then the tracks or entries.
 * The albums tab and each artist start with their shuffles. What plays is named by its media
 * id, a [PlayRequest] that Rust resolves, so a car asking by id alone gets the same thing ([item]).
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

    fun root(): MediaItem = folder(ROOT_ID, "")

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
            ALBUMS_ID -> shuffles(null) + source.albums().map(::album)
            ARTISTS_ID -> source.artists().map(::artist)
            PLAYLISTS_ID -> source.playlists().map(::playlist)
            QUEUE_ID -> source.queue().map(::queueBlock)
            else -> nested(parentId)
        }

    private fun nested(parentId: String): List<MediaItem>? {
        idOf(ARTIST_PREFIX, parentId)?.let { id -> return source.artistAlbums(id)?.let { shuffles(id) + it.map(::album) } }
        idOf(ALBUM_PREFIX, parentId)?.let { id ->
            val a = source.album(id) ?: return null
            val actions =
                listOf(
                    action(PlayRequest.Album(id, null), R.string.action_play),
                    action(PlayRequest.Enqueue(id, playlist = false, next = true), R.string.action_play_next),
                    action(PlayRequest.Enqueue(id, playlist = false, next = false), R.string.action_add_to_queue),
                )
            return actions + a.tracks.map { track(a.tile, it.first, it.second, it.third) }
        }
        idOf(PLAYLIST_PREFIX, parentId)?.let { id ->
            val entries = source.playlist(id)?.second ?: return null
            val actions =
                listOf(
                    action(PlayRequest.Playlist(id, null), R.string.action_play),
                    action(PlayRequest.Enqueue(id, playlist = true, next = true), R.string.action_play_next),
                    action(PlayRequest.Enqueue(id, playlist = true, next = false), R.string.action_add_to_queue),
                    action(PlayRequest.PlaylistShuffle(songs = false, playlist = id), R.string.shuffle_albums),
                    action(PlayRequest.PlaylistShuffle(songs = true, playlist = id), R.string.shuffle_songs),
                )
            return actions + entries.filterNot { it.missing }.map { entry(id, it) }
        }
        return null
    }

    /** `shuffle albums` and `shuffle songs` of artist [artist], or the library (AUT-6). */
    private fun shuffles(artist: Long?): List<MediaItem> =
        listOf(
            action(PlayRequest.Shuffle(songs = false, artist = artist), R.string.shuffle_albums),
            action(PlayRequest.Shuffle(songs = true, artist = artist), R.string.shuffle_songs),
        )

    /** The search's results (AUT-7): albums, then artists, then tracks; empty if none match. */
    fun search(query: String): List<MediaItem> {
        if (query.isBlank()) return emptyList()
        val found = source.search(query)
        return found.albums.map(::album) + found.artists.map(::artist) + found.tracks.map(::hit)
    }

    /** The item [mediaId] names, rebuilt from the library with its titles and artwork (AUT-8). */
    fun item(mediaId: String): MediaItem? {
        if (mediaId == ROOT_ID) return root()
        idOf(ARTIST_PREFIX, mediaId)?.let { id -> return source.artists().firstOrNull { it.id == id }?.let(::artist) }
        idOf(ALBUM_PREFIX, mediaId)?.let { id -> return source.album(id)?.let { album(it.tile) } }
        idOf(PLAYLIST_PREFIX, mediaId)?.let { id -> return source.playlists().firstOrNull { it.id == id }?.let(::playlist) }
        val parent = parsePlayRequest(mediaId)?.let(::parentOf) ?: ROOT_ID.takeIf { mediaId in TABS }
        return parent?.let(::children)?.firstOrNull { it.mediaId == mediaId }
    }

    /** The folder that lists [request]'s item; null for one the tree never shows. */
    private fun parentOf(request: PlayRequest): String? =
        when (request) {
            is PlayRequest.Album -> ALBUM_PREFIX + request.album
            is PlayRequest.Enqueue -> (if (request.playlist) PLAYLIST_PREFIX else ALBUM_PREFIX) + request.id
            is PlayRequest.Playlist -> PLAYLIST_PREFIX + request.playlist
            is PlayRequest.PlaylistShuffle -> PLAYLIST_PREFIX + request.playlist
            is PlayRequest.Shuffle -> request.artist?.let { ARTIST_PREFIX + it } ?: ALBUMS_ID
            is PlayRequest.QueueBlock -> QUEUE_ID
            is PlayRequest.Albums, is PlayRequest.Track -> null
        }

    /** “artist · 1973” (AUT-5): the name cut so the year always shows. */
    private fun pair(
        first: String,
        second: String?,
    ): String =
        listOf(capped(first), second.orEmpty())
            .filter { it.isNotEmpty() }
            .joinToString(text(R.string.browse_separator))

    private fun album(a: AlbumTile): MediaItem {
        val title = a.title.ifEmpty { text(R.string.album_unknown) }
        return folder(
            ALBUM_PREFIX + a.id,
            title,
            pair(a.artist.ifEmpty { text(R.string.header_unknown_artist) }, a.year?.toString()),
            art(a.coverPath, title),
            type = MediaMetadata.MEDIA_TYPE_ALBUM,
        )
    }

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
            art(album.coverPath, album.title),
            type = MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(artist).setAlbumTitle(album.title) }

    private fun hit(t: TrackHit): MediaItem =
        leaf(
            PlayRequest.Album(t.albumId, t.id).mediaId(),
            t.title,
            pair(t.artist.ifEmpty { text(R.string.header_unknown_artist) }, t.albumTitle),
            art(t.coverPath, t.albumTitle),
            type = MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(t.artist).setAlbumTitle(t.albumTitle) }

    private fun artist(a: ArtistRow): MediaItem {
        val name = a.name.ifEmpty { text(R.string.header_unknown_artist) }
        return folder(
            ARTIST_PREFIX + a.id,
            name,
            quantity(R.plurals.artist_albums, a.albumCount.toInt()),
            art(a.imagePath ?: a.coverPaths.firstOrNull(), name),
            grid = true,
            type = MediaMetadata.MEDIA_TYPE_ARTIST,
        )
    }

    private fun playlist(p: PlaylistRow): MediaItem =
        folder(
            PLAYLIST_PREFIX + p.id,
            p.name,
            quantity(R.plurals.playlist_items, p.items.toInt()),
            art(p.coverPaths.firstOrNull(), p.name),
            type = MediaMetadata.MEDIA_TYPE_PLAYLIST,
        )

    private fun entry(
        playlist: Long,
        e: PlaylistEntry,
    ): MediaItem {
        val title = e.title.ifEmpty { text(R.string.album_unknown) }
        return leaf(
            PlayRequest.Playlist(playlist, e.id).mediaId(),
            title,
            if (e.isAlbum) pair(e.artist, e.year?.toString()) else pair(e.artist, e.album),
            art(e.coverPath, if (e.isAlbum) title else e.album ?: title),
            type = if (e.isAlbum) MediaMetadata.MEDIA_TYPE_ALBUM else MediaMetadata.MEDIA_TYPE_MUSIC,
        ) { setArtist(e.artist) }
    }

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
            art(b.coverPaths.firstOrNull(), title),
            type = MediaMetadata.MEDIA_TYPE_MIXED,
        )
    }

    /** An action row (`play`, `shuffle songs`…): a line of text, also inside a grid. */
    private fun action(
        request: PlayRequest,
        label: Int,
    ): MediaItem = leaf(request.mediaId(), text(label), null, null, type = MediaMetadata.MEDIA_TYPE_MIXED) { setExtras(LIST_ROW) }

    private fun leaf(
        id: String,
        title: String,
        subtitle: String?,
        art: Uri?,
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
                    .setIsBrowsable(false)
                    .setMediaType(type)
                    .also { b -> art?.let(b::setArtworkUri) }
                    .more()
                    .build(),
            ).build()

    private fun folder(
        id: String,
        title: String,
        subtitle: String? = null,
        art: Uri? = null,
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
                    .also { b -> art?.let(b::setArtworkUri) }
                    .also { b -> if (grid) b.setExtras(GRID) }
                    .build(),
            ).build()

    /**
     * Where a browser reads the thumbnail at [path] ([ArtworkProvider]), or without one, the
     * app's placeholder drawn with [title]; null without a package (tests).
     */
    private fun art(
        path: String?,
        title: String,
    ): Uri? {
        val pkg = packageName ?: return null
        return if (path != null) artworkUri(pkg, File(path).name) else placeholderUri(pkg, title)
    }

    companion object {
        private val TABS = setOf(ALBUMS_ID, ARTISTS_ID, PLAYLISTS_ID, QUEUE_ID)

        /** A folder whose children show as a grid, albums as they are on the phone (AUT-3). */
        private val GRID =
            Bundle().apply {
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
            }

        /** One item as a list row, whatever its folder's style: the action rows above a grid. */
        private val LIST_ROW =
            Bundle().apply {
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_SINGLE_ITEM, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
            }

        private fun idOf(
            prefix: String,
            id: String,
        ): Long? = if (id.startsWith(prefix)) id.removePrefix(prefix).toLongOrNull() else null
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
