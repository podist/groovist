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

    private val shuffleAll = listOf(PlayRequest.Shuffle(false, null), PlayRequest.Shuffle(true, null))

    private fun requests(items: List<MediaItem>?) = items?.map { parsePlayRequest(it.mediaId) ?: it.mediaId }

    @Test
    fun the_root_has_four_tabs() {
        assertEquals(listOf(ALBUMS_ID, ARTISTS_ID, PLAYLISTS_ID, QUEUE_ID), ids(tree.children(ROOT_ID)))
        assertTrue(tree.children(ROOT_ID)!!.all { it.mediaMetadata.isBrowsable == true && it.mediaMetadata.isPlayable == false })
    }

    @Test
    fun albums_start_with_the_shuffles_and_open_to_their_actions_and_tracks() {
        val albums = tree.children(ALBUMS_ID)!!
        assertEquals(shuffleAll + listOf("album:2", "album:1"), requests(albums))
        assertEquals(listOf("Joni Mitchell · 1974", "Joni Mitchell · 1971"), subtitles(albums.drop(2)))
        // Tapping an album opens it: Android Auto would play anything playable.
        assertTrue(albums.drop(2).all { it.mediaMetadata.isBrowsable == true && it.mediaMetadata.isPlayable == false })
        assertEquals(
            listOf(
                PlayRequest.Album(1, null),
                PlayRequest.Enqueue(1, playlist = false, next = true),
                PlayRequest.Enqueue(1, playlist = false, next = false),
                PlayRequest.Album(1, 11),
                PlayRequest.Album(1, 12),
            ),
            requests(tree.children("album:1")),
        )
        assertEquals(
            listOf("s${R.string.action_play}", "s${R.string.action_play_next}", "s${R.string.action_add_to_queue}"),
            tree.children("album:1")!!.take(3).map { it.mediaMetadata.title.toString() },
        )
        // An album that's gone, or a track, has no children.
        assertNull(tree.children("album:2"))
        assertNull(tree.children(PlayRequest.Album(1, 11).mediaId()))
    }

    @Test
    fun artists_count_their_albums_and_open_to_their_shuffles_and_albums() {
        val artists = tree.children(ARTISTS_ID)!!
        assertEquals(listOf("q${R.plurals.artist_albums}:2"), subtitles(artists))
        assertEquals(
            listOf(PlayRequest.Shuffle(false, 7), PlayRequest.Shuffle(true, 7), "album:1", "album:2"),
            requests(tree.children(artists[0].mediaId)),
        )
        assertNull(tree.children("artist:99"))
        assertNull(tree.children("artist:x"))
    }

    @Test
    fun playlists_open_to_their_actions_and_the_entries_that_are_there() {
        val playlists = tree.children(PLAYLISTS_ID)!!
        assertEquals(listOf("list:3"), ids(playlists))
        assertEquals(
            listOf(
                PlayRequest.Playlist(3, null),
                PlayRequest.Enqueue(3, playlist = true, next = true),
                PlayRequest.Enqueue(3, playlist = true, next = false),
                PlayRequest.PlaylistShuffle(false, 3),
                PlayRequest.PlaylistShuffle(true, 3),
                PlayRequest.Playlist(3, 30),
                PlayRequest.Playlist(3, 31),
            ),
            requests(tree.children("list:3")),
        )
        assertEquals(listOf("Joni Mitchell · 1971", "Joni Mitchell · Court and Spark"), subtitles(tree.children("list:3")!!.drop(5)))
        assertNull(tree.children("list:9"))
    }

    @Test
    fun the_queue_lists_its_blocks_to_skip_to() {
        val queue = tree.children(QUEUE_ID)!!
        assertEquals(listOf(PlayRequest.QueueBlock(5), PlayRequest.QueueBlock(6), PlayRequest.QueueBlock(8)), requests(queue))
        assertEquals("s${R.string.queue_shuffle}", queue[1].mediaMetadata.title)
        assertEquals("s${R.string.queue_all_songs} · q${R.plurals.album_tracks}:40", queue[1].mediaMetadata.subtitle)
        assertEquals("Joni Mitchell · s${R.string.queue_song}", queue[2].mediaMetadata.subtitle)
    }

    @Test
    fun search_answers_albums_then_artists_then_songs() {
        val found = tree.search("joni")
        assertEquals(listOf("album:1", "artist:7", PlayRequest.Album(2, 21).mediaId()), ids(found))
        assertEquals(emptyList<MediaItem>(), tree.search("zzz"))
        assertEquals(emptyList<MediaItem>(), tree.search("  "))
    }

    @Test
    fun an_item_is_rebuilt_from_its_id_alone() {
        fun title(id: String) =
            tree
                .item(id)
                ?.mediaMetadata
                ?.title
                ?.toString()
        assertEquals("Blue", title("album:1"))
        assertEquals("s${R.string.action_play}", title(PlayRequest.Album(1, null).mediaId()))
        assertEquals("My Old Man", title(PlayRequest.Album(1, 12).mediaId()))
        assertEquals("s${R.string.action_add_to_queue}", title(PlayRequest.Enqueue(1, playlist = false, next = false).mediaId()))
        assertEquals("Joni Mitchell", title("artist:7"))
        assertEquals("s${R.string.shuffle_songs}", title(PlayRequest.Shuffle(true, 7).mediaId()))
        assertEquals("s${R.string.shuffle_albums}", title(PlayRequest.Shuffle(false, null).mediaId()))
        assertEquals("Drive", title("list:3"))
        assertEquals("s${R.string.shuffle_albums}", title(PlayRequest.PlaylistShuffle(false, 3).mediaId()))
        assertEquals("s${R.string.action_play_next}", title(PlayRequest.Enqueue(3, playlist = true, next = true).mediaId()))
        assertEquals("Help Me", title(PlayRequest.Playlist(3, 31).mediaId()))
        assertEquals("Help Me", title(PlayRequest.QueueBlock(8).mediaId()))
        assertEquals(ALBUMS_ID, tree.item(ALBUMS_ID)!!.mediaId)
        assertEquals(ROOT_ID, tree.item(ROOT_ID)!!.mediaId)
        // Gone, missing or never there.
        for (id in listOf(
            "album:9",
            "artist:9",
            "list:9",
            PlayRequest.Album(9, null).mediaId(),
            PlayRequest.Album(1, 99).mediaId(),
            PlayRequest.Playlist(3, 32).mediaId(),
            PlayRequest.QueueBlock(99).mediaId(),
            PlayRequest.Track(21).mediaId(),
            "nonsense",
        )) {
            assertNull(id, tree.item(id))
        }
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
