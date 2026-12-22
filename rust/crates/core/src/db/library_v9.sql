-- SPDX-License-Identifier: MIT
-- library.db v9: find an album by its identity (a restored queue's blocks, later playlists'
-- entries) without scanning every album.
CREATE INDEX library.album_identity ON album (title, artist);
CREATE INDEX library.album_release ON album (lower(mb_release_id));
