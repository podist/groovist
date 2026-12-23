// SPDX-License-Identifier: MIT
@file:OptIn(UnstableApi::class)

package io.github.groovist.app

import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import io.github.groovist.app.core.AlbumHeader
import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.ArtistRow
import io.github.groovist.app.core.PlaylistEntry
import io.github.groovist.app.core.PlaylistRow
import io.github.groovist.app.core.QueueBlock
import io.github.groovist.app.core.QueueBlockKind
import io.github.groovist.app.core.SearchResults
import io.github.groovist.app.core.TrackHit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BrowseTreeTest {
    private val blue = AlbumTile(1, "Blue", "Joni Mitchell", 1971u, null, 2u, 0u)
    private val court = AlbumTile(2, "Court and Spark", "Joni Mitchell", 1974u, null, 1u, 0u)
    private val joni = ArtistRow(7, "Joni Mitchell", AlbumHeader.Letter("J"), 2u, null, emptyList())

    private val source =
        object : BrowseSource {
            override fun albums() = listOf(court, blue)

            override fun artists() = listOf(joni)

            override fun artistAlbums(id: Long) = if (id == 7L) listOf(blue, court) else null

            override fun album(id: Long) =
                when (id) {
                    1L -> BrowseAlbum(blue, listOf(Triple(11L, "All I Want", "Joni Mitchell"), Triple(12L, "My Old Man", "Joni Mitchell")))
                    else -> null
                }

            override fun playlists() = listOf(PlaylistRow(3, "Drive", 2u, 0u, emptyList()))

            override fun playlist(id: Long) =
                if (id == 3L) {
                    "Drive" to
                        listOf(
                            PlaylistEntry(30, true, 1, null, false, "Blue", "Joni Mitchell", null, 1971u, 2u, 0u, null),
                            PlaylistEntry(31, false, 2, 21, false, "Help Me", "Joni Mitchell", "Court and Spark", 1974u, 1u, 0u, null),
                            PlaylistEntry(32, false, null, null, true, "Gone", "Nobody", null, null, 0u, 0u, null),
                        )
                } else {
                    null
                }

            override fun queue() =
                listOf(
                    QueueBlock(5u, QueueBlockKind.ALBUM, 1, "Blue", "Joni Mitchell", emptyList(), 2u),
                    QueueBlock(6u, QueueBlockKind.SHUFFLE, null, "", "", emptyList(), 40u),
                    QueueBlock(8u, QueueBlockKind.TRACK, 2, "Help Me", "Joni Mitchell", emptyList(), 1u),
                )

            override fun search(query: String) =
                if (query == "joni") {
                    SearchResults(listOf(blue), listOf(joni), listOf(TrackHit(21, "Help Me", "Joni Mitchell", 2, "Court and Spark", null)))
                } else {
                    SearchResults(emptyList(), emptyList(), emptyList())
                }
        }

    private val tree =
        BrowseTree(source, null, { id, n -> "q$id:$n" }) { id, args ->
            when (id) {
                R.string.browse_separator -> " · "
                else -> "s$id" + args.joinToString(",", prefix = "(", postfix = ")").takeIf { args.isNotEmpty() }.orEmpty()
            }
        }

    private fun ids(items: List<MediaItem>?) = items?.map { it.mediaId }

    private fun subtitles(items: List<MediaItem>?) = items?.map { it.mediaMetadata.subtitle.toString() }

    @Test
    fun the_root_has_four_tabs() {
        assertEquals(listOf(ALBUMS_ID, ARTISTS_ID, PLAYLISTS_ID, QUEUE_ID), ids(tree.children(ROOT_ID)))
        assertTrue(tree.children(ROOT_ID)!!.all { it.mediaMetadata.isBrowsable == true && it.mediaMetadata.isPlayable == false })
    }

    @Test
    fun albums_play_whole_and_open_their_tracks() {
        val albums = tree.children(ALBUMS_ID)!!
        assertEquals(listOf(PlayRequest.Album(2, null), PlayRequest.Album(1, null)), albums.map { parsePlayRequest(it.mediaId) })
        assertEquals(listOf("Joni Mitchell · 1974", "Joni Mitchell · 1971"), subtitles(albums))
        assertTrue(albums.all { it.mediaMetadata.isBrowsable == true && it.mediaMetadata.isPlayable == true })
        val tracks = tree.children(albums[1].mediaId)
        assertEquals(listOf(PlayRequest.Album(1, 11), PlayRequest.Album(1, 12)), tracks!!.map { parsePlayRequest(it.mediaId) })
        assertTrue(tracks.none { it.mediaMetadata.isBrowsable == true })
        // A track, or an album that's gone, has no children.
        assertNull(tree.children(tracks[0].mediaId))
        assertNull(tree.children(albums[0].mediaId))
    }

    @Test
    fun artists_count_their_albums_and_open_them_oldest_first() {
        val artists = tree.children(ARTISTS_ID)!!
        assertEquals(listOf("q${R.plurals.artist_albums}:2"), subtitles(artists))
        assertEquals(
            listOf(PlayRequest.Album(1, null), PlayRequest.Album(2, null)),
            tree.children(artists[0].mediaId)!!.map {
                parsePlayRequest(it.mediaId)
            },
        )
        assertNull(tree.children("artist:99"))
        assertNull(tree.children("artist:x"))
    }

    @Test
    fun playlists_play_whole_or_from_an_entry_that_is_there() {
        val playlists = tree.children(PLAYLISTS_ID)!!
        assertEquals(listOf(PlayRequest.Playlist(3, null)), playlists.map { parsePlayRequest(it.mediaId) })
        val entries = tree.children(playlists[0].mediaId)!!
        assertEquals(listOf(PlayRequest.Playlist(3, 30), PlayRequest.Playlist(3, 31)), entries.map { parsePlayRequest(it.mediaId) })
        assertEquals(listOf("Joni Mitchell · 1971", "Joni Mitchell · Court and Spark"), subtitles(entries))
        assertNull(tree.children(PlayRequest.Playlist(9, null).mediaId()))
        assertNull(tree.children(entries[0].mediaId))
    }

    @Test
    fun the_queue_lists_its_blocks_to_skip_to() {
        val queue = tree.children(QUEUE_ID)!!
        assertEquals(
            listOf(PlayRequest.QueueBlock(5), PlayRequest.QueueBlock(6), PlayRequest.QueueBlock(8)),
            queue.map {
                parsePlayRequest(it.mediaId)
            },
        )
        assertEquals("s${R.string.queue_shuffle}", queue[1].mediaMetadata.title)
        assertEquals("s${R.string.queue_all_songs} · q${R.plurals.album_tracks}:40", queue[1].mediaMetadata.subtitle)
        assertEquals("Joni Mitchell · s${R.string.queue_song}", queue[2].mediaMetadata.subtitle)
    }

    @Test
    fun search_answers_albums_then_artists_then_songs() {
        val found = tree.search("joni")
        assertEquals(listOf(PlayRequest.Album(1, null).mediaId(), "artist:7", PlayRequest.Album(2, 21).mediaId()), ids(found))
        assertEquals(emptyList<MediaItem>(), tree.search("zzz"))
        assertEquals(emptyList<MediaItem>(), tree.search("  "))
    }

    @Test
    fun an_item_is_rebuilt_from_its_id_alone() {
        assertEquals("Blue", tree.item(PlayRequest.Album(1, null).mediaId())!!.mediaMetadata.title)
        assertEquals("My Old Man", tree.item(PlayRequest.Album(1, 12).mediaId())!!.mediaMetadata.title)
        assertEquals("Joni Mitchell", tree.item("artist:7")!!.mediaMetadata.title)
        assertEquals("Drive", tree.item(PlayRequest.Playlist(3, null).mediaId())!!.mediaMetadata.title)
        assertEquals("Help Me", tree.item(PlayRequest.Playlist(3, 31).mediaId())!!.mediaMetadata.title)
        assertEquals("Help Me", tree.item(PlayRequest.QueueBlock(8).mediaId())!!.mediaMetadata.title)
        assertEquals(ALBUMS_ID, tree.item(ALBUMS_ID)!!.mediaId)
        assertEquals(ROOT_ID, tree.item(ROOT_ID)!!.mediaId)
        // Gone, missing or never there.
        assertNull(tree.item(PlayRequest.Album(9, null).mediaId()))
        assertNull(tree.item(PlayRequest.Album(1, 99).mediaId()))
        assertNull(tree.item(PlayRequest.Playlist(3, 32).mediaId()))
        assertNull(tree.item(PlayRequest.QueueBlock(99).mediaId()))
        assertNull(tree.item("nonsense"))
    }

    @Test
    fun long_names_are_cut_on_characters_people_see() {
        assertEquals("short", capped("short"))
        val thirty = "a".repeat(NAME_MAX)
        assertEquals(thirty, capped(thirty))
        assertEquals("a".repeat(NAME_MAX - 1) + "…", capped(thirty + "b"))
        // A flag is two code points: never split.
        val flags = "🇫🇷".repeat(NAME_MAX + 1)
        assertEquals("🇫🇷".repeat(NAME_MAX - 1) + "…", capped(flags))
    }

    @Test
    fun pages_cut_the_list() {
        val all = (1..5).toList()
        assertEquals(listOf(3, 4), pageOf(all, 1, 2))
        assertEquals(listOf(5), pageOf(all, 2, 2))
        assertEquals(emptyList<Int>(), pageOf(all, 3, 2))
        assertEquals(all, pageOf(all, 0, 0))
        assertEquals(emptyList<Int>(), pageOf(all, Int.MAX_VALUE, Int.MAX_VALUE))
    }
}
