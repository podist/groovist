// SPDX-License-Identifier: MIT
//! The block queue (QUE-1 to QUE-9): a list of blocks, each played through in order. The
//! first block is the one playing; when it ends it leaves the queue and the next starts.
//!
//! This is the model alone, in library track ids: the player follows it, and
//! [`crate::db::Db`] builds blocks from the library and keeps the queue across restarts.

/// What a shuffle draws from (QUE-5, QUE-6): the list it was started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    Artist(i64),
    Playlist(i64),
}

/// What a block is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// A library album, in track order (also each block of `shuffle albums`).
    Album(i64),
    /// `shuffle songs`, of an artist or playlist (its name) or the whole library (`None`).
    Shuffle(Option<String>),
    /// A playlist (QUE-4): its entries in order, or shuffled from `seed` (`shuffle albums`
    /// on it, QUE-6), each album entry whole; only those in `part`. `albums[i]` is whether
    /// track `i` is from an album entry, which plays with album gain (PLY-6); `starts` holds
    /// each entry's first track, in order, where `next album` steps to (QUE-9), and
    /// `entries` the id of the entry starting there.
    Playlist {
        id: i64,
        seed: Option<u64>,
        part: Part,
        albums: Vec<bool>,
        starts: Vec<usize>,
        entries: Vec<i64>,
    },
    /// One song alone, put in from search; it plays with track gain.
    Track,
}

/// Which of a playlist's entries a playlist block holds, by entry id. `play next` during a
/// playlist splits its block after the playing entry, so what's put in plays before the rest:
/// the playing part keeps just its entries, the rest takes every other (and any added later).
/// Each entry stays in its part when the playlist is edited, so a move or a removal never
/// plays one twice or loses one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Part {
    /// Every entry.
    #[default]
    All,
    /// Only these.
    Only(Vec<i64>),
    /// Every entry but these.
    Except(Vec<i64>),
}

impl Part {
    /// Whether entry `entry` is in this part.
    #[must_use]
    pub fn holds(&self, entry: i64) -> bool {
        match self {
            Self::All => true,
            Self::Only(ids) => ids.contains(&entry),
            Self::Except(ids) => !ids.contains(&entry),
        }
    }

    /// This part split after `heard` (its entries up to and including the playing one): the
    /// part keeping them, and the part of the rest.
    fn split(&self, heard: &[i64]) -> (Self, Self) {
        let rest = match self {
            Self::All => Self::Except(heard.to_vec()),
            Self::Only(ids) => {
                Self::Only(ids.iter().copied().filter(|e| !heard.contains(e)).collect())
            }
            Self::Except(ids) => Self::Except([ids.as_slice(), heard].concat()),
        };
        (Self::Only(heard.to_vec()), rest)
    }
}

/// One block: what it is and its tracks in play order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Unique in this queue; minted by [`Queue`].
    pub id: u64,
    pub kind: BlockKind,
    pub tracks: Vec<i64>,
}

impl Block {
    /// Whether ReplayGain's smart mode uses album gain for its track `track`: album blocks
    /// (and those of `shuffle albums`) and a playlist's album entries play as albums; a song
    /// shuffle, a playlist's single tracks and a lone song as single tracks.
    #[must_use]
    pub fn in_album(&self, track: usize) -> bool {
        match &self.kind {
            BlockKind::Album(_) => true,
            BlockKind::Shuffle(_) | BlockKind::Track => false,
            BlockKind::Playlist { albums, .. } => albums.get(track).copied().unwrap_or(false),
        }
    }
}

/// A block to add: its kind and tracks (the queue gives it an id). Empty ones are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBlock {
    pub kind: BlockKind,
    pub tracks: Vec<i64>,
}

/// A place in the queue: a block and a track index within it. Stays valid while that
/// block is queued, whatever happens around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pos {
    pub block: u64,
    pub track: usize,
}

/// The queue: its blocks, the first one playing, and the track of it that's current.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Queue {
    blocks: Vec<Block>,
    /// The current track's index in the first block.
    track: usize,
    last_id: u64,
}

impl Queue {
    /// A queue of `blocks` (as restored), at track `track` of the first (clamped).
    #[must_use]
    pub fn restored(blocks: Vec<NewBlock>, track: usize) -> Self {
        let mut q = Self::default();
        q.blocks = q.mint(blocks);
        q.track = track.min(q.blocks.first().map_or(0, |b| b.tracks.len() - 1));
        q
    }

    #[must_use]
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The current track: its place and library id.
    #[must_use]
    pub fn current(&self) -> Option<(Pos, i64)> {
        let b = self.blocks.first()?;
        Some((
            Pos {
                block: b.id,
                track: self.track,
            },
            b.tracks[self.track],
        ))
    }

    /// The block holding `pos`, if it's still queued.
    #[must_use]
    pub fn block(&self, pos: Pos) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == pos.block)
    }

    /// The track that plays after `pos` (into the next block at a block's end); `None` at
    /// the queue's end or if `pos` is gone.
    #[must_use]
    pub fn after(&self, pos: Pos) -> Option<(Pos, i64)> {
        let i = self.blocks.iter().position(|b| b.id == pos.block)?;
        let b = &self.blocks[i];
        if pos.track + 1 < b.tracks.len() {
            return Some((
                Pos {
                    block: b.id,
                    track: pos.track + 1,
                },
                b.tracks[pos.track + 1],
            ));
        }
        let next = self.blocks.get(i + 1)?;
        Some((
            Pos {
                block: next.id,
                track: 0,
            },
            next.tracks[0],
        ))
    }

    /// Up to `n` tracks from the current one on, in play order.
    #[must_use]
    pub fn upcoming(&self, n: usize) -> Vec<(Pos, i64)> {
        let mut out = Vec::new();
        let mut at = self.current();
        while let Some(here) = at {
            if out.len() == n {
                break;
            }
            out.push(here);
            at = self.after(here.0);
        }
        out
    }

    /// Playback reached `pos`, a track of the current block or the next block's start
    /// (the engine moved on by itself, or a skip landed there): a finished block leaves the
    /// queue (QUE-7). False for any other place (nothing changes): one the engine took from
    /// [`Queue::after`] before blocks were put in between, which must not skip them.
    pub fn reached(&mut self, pos: Pos) -> bool {
        let i = match self.blocks.iter().position(|b| b.id == pos.block) {
            Some(0) if pos.track < self.blocks[0].tracks.len() => 0,
            Some(1) if pos.track == 0 => 1,
            _ => return false,
        };
        self.blocks.drain(..i);
        self.track = pos.track;
        true
    }

    /// Tap to play (QUE-1, BRW-9): the first of `blocks` replaces the current block,
    /// starting at its track `start`; the rest follow it. Everything after stays.
    pub fn play(&mut self, blocks: Vec<NewBlock>, start: usize) {
        let new = self.mint(blocks);
        let Some(first) = new.first() else {
            return;
        };
        let start = start.min(first.tracks.len() - 1);
        let end = usize::from(!self.blocks.is_empty());
        self.blocks.splice(..end, new);
        self.track = start;
    }

    /// `play next` (QUE-2): right after the current block; in a playlist, right after the
    /// playing entry (the rest of the playlist follows them). Into an empty queue, the first
    /// becomes current, at its start.
    pub fn play_next(&mut self, blocks: Vec<NewBlock>) {
        let new = self.mint(blocks);
        if self.blocks.is_empty() {
            self.track = 0;
            self.blocks = new;
        } else if !new.is_empty() {
            self.put_next(new);
        }
    }

    /// `blocks` right after the current block, splitting a playlist after its playing entry.
    fn put_next(&mut self, blocks: Vec<Block>) {
        let rest = self.split_current();
        let at = 1 + blocks.len();
        self.blocks.splice(1..1, blocks);
        if let Some(rest) = rest {
            self.blocks.insert(at, rest);
        }
    }

    /// The entries of the playing playlist after its playing one, split off into a block of
    /// their own (the playing block keeps the entries up to it). `None` if the current block
    /// isn't a playlist, or is on its last entry.
    fn split_current(&mut self) -> Option<Block> {
        let id = self.last_id + 1;
        let Some(Block {
            kind:
                BlockKind::Playlist {
                    id: playlist,
                    seed,
                    part,
                    albums,
                    starts,
                    entries,
                },
            tracks,
            ..
        }) = self.blocks.first_mut()
        else {
            return None;
        };
        let k = starts
            .iter()
            .position(|&s| s > self.track && s < tracks.len())?;
        let at = starts[k];
        let (mine, theirs) = part.split(entries.get(..k)?);
        let rest = Block {
            id,
            kind: BlockKind::Playlist {
                id: *playlist,
                seed: *seed,
                part: theirs,
                albums: albums.split_off(at.min(albums.len())),
                starts: starts.split_off(k).into_iter().map(|s| s - at).collect(),
                entries: entries.split_off(k),
            },
            tracks: tracks.split_off(at),
        };
        *part = mine;
        self.last_id = id;
        Some(rest)
    }

    /// `add to queue` (QUE-3): at the end. Into an empty queue, the first becomes current.
    pub fn add(&mut self, blocks: Vec<NewBlock>) {
        let new = self.mint(blocks);
        if self.blocks.is_empty() {
            self.track = 0;
        }
        self.blocks.extend(new);
    }

    /// A shuffle (QUE-5, QUE-6): `blocks` replace the whole queue, from the first's start.
    /// Nothing changes if they're all empty.
    pub fn replace(&mut self, blocks: Vec<NewBlock>) {
        let new = self.mint(blocks);
        if !new.is_empty() {
            self.blocks = new;
            self.track = 0;
        }
    }

    /// `next`: the next track, into the next block at a block's end. False at the last
    /// track of all (nothing changes).
    pub fn skip_next(&mut self) -> bool {
        let Some((pos, _)) = self.current().and_then(|(p, _)| self.after(p)) else {
            return false;
        };
        self.reached(pos)
    }

    /// `previous` within the block (finished blocks are gone). False at its first track.
    pub fn skip_previous(&mut self) -> bool {
        if self.blocks.is_empty() || self.track == 0 {
            return false;
        }
        self.track -= 1;
        true
    }

    /// `next album` (QUE-9): the start of the next entry in a playlist, else of the next
    /// block. False at the last of both.
    pub fn next_album(&mut self) -> bool {
        if let Some(Block {
            kind: BlockKind::Playlist { starts, .. },
            tracks,
            ..
        }) = self.blocks.first()
            && let Some(&start) = starts.iter().find(|&&s| s > self.track && s < tracks.len())
        {
            self.track = start;
            return true;
        }
        self.next_block()
    }

    /// The start of the next block (the current one leaves, as if played). False at the
    /// last block.
    pub fn next_block(&mut self) -> bool {
        let Some(next) = self.blocks.get(1).map(|b| b.id) else {
            return false;
        };
        self.reached(Pos {
            block: next,
            track: 0,
        })
    }

    /// Track `track` of the current block (the queue screen). False if there's none.
    pub fn skip_to(&mut self, track: usize) -> bool {
        match self.blocks.first() {
            Some(b) if track < b.tracks.len() => {
                self.track = track;
                true
            }
            _ => false,
        }
    }

    /// `remove` in the queue screen (QUE-8). Removing the current block skips to the start
    /// of the first block left after it; removing every block empties the queue.
    pub fn remove(&mut self, ids: &[u64]) {
        let current = self.blocks.first().map(|b| b.id);
        self.blocks.retain(|b| !ids.contains(&b.id));
        if current.is_some() && self.blocks.first().map(|b| b.id) != current {
            self.track = 0;
        }
    }

    /// `play next` on selected blocks in the queue screen (QUE-8): moved right after the
    /// current block, keeping their order, as [`Queue::play_next`] puts them. The current
    /// block stays where it is.
    pub fn move_next(&mut self, ids: &[u64]) {
        if self.blocks.is_empty() {
            return;
        }
        let rest = self.blocks.split_off(1);
        let (moved, others): (Vec<Block>, Vec<Block>) =
            rest.into_iter().partition(|b| ids.contains(&b.id));
        self.blocks.extend(others);
        if !moved.is_empty() {
            self.put_next(moved);
        }
    }

    /// Block `id` as the library has it now, after a rescan: its kind and tracks replaced;
    /// `None` (its album gone) removes it, as [`Queue::remove`] does. In the current block the
    /// current track stays current if it's still there, else its place does (clamped).
    pub fn renew(&mut self, id: u64, block: Option<NewBlock>) {
        let Some(i) = self.blocks.iter().position(|b| b.id == id) else {
            return;
        };
        let Some(block) = block.filter(|b| !b.tracks.is_empty()) else {
            self.remove(&[id]);
            return;
        };
        if i == 0 {
            let now = self.blocks[0].tracks[self.track];
            // Its place if the track is still there (a playlist can hold it twice), else
            // wherever it is now.
            if block.tracks.get(self.track) != Some(&now) {
                match block.tracks.iter().position(|&t| t == now) {
                    Some(at) => self.track = at,
                    // A playlist's playing entry removed: the next entry after it still there;
                    // with none, the playlist (or its part) is done, rather than going back to
                    // a track already heard.
                    None if entry_gone(&self.blocks[0], self.track, &block) => {
                        if let Some(at) = next_entry(&self.blocks[0], self.track, &block) {
                            self.track = at;
                        } else {
                            self.remove(&[id]);
                            return;
                        }
                    }
                    None => self.track = self.track.min(block.tracks.len() - 1),
                }
            }
        }
        self.blocks[i].kind = block.kind;
        self.blocks[i].tracks = block.tracks;
    }

    /// `blocks` with ids, empty ones dropped.
    fn mint(&mut self, blocks: Vec<NewBlock>) -> Vec<Block> {
        blocks
            .into_iter()
            .filter(|b| !b.tracks.is_empty())
            .map(|b| {
                self.last_id += 1;
                Block {
                    id: self.last_id,
                    kind: b.kind,
                    tracks: b.tracks,
                }
            })
            .collect()
    }
}

/// Whether playlist block `old`'s entry playing at track `track` is gone from `new`, its
/// renewal (not just one of its tracks). False if they aren't both playlist blocks.
fn entry_gone(old: &Block, track: usize, new: &NewBlock) -> bool {
    let (
        BlockKind::Playlist {
            starts, entries, ..
        },
        BlockKind::Playlist {
            entries: new_entries,
            ..
        },
    ) = (&old.kind, &new.kind)
    else {
        return false;
    };
    let playing = starts.iter().rposition(|&s| s <= track);
    playing
        .and_then(|k| entries.get(k))
        .is_some_and(|e| !new_entries.contains(e))
}

/// Where playlist block `old`, at track `track`, goes on in `new`, its renewal, once the
/// playing entry is gone: the start of the first entry after it that `new` still has. `None`
/// if there's none (or they aren't both playlist blocks).
fn next_entry(old: &Block, track: usize, new: &NewBlock) -> Option<usize> {
    let (
        BlockKind::Playlist {
            starts, entries, ..
        },
        BlockKind::Playlist {
            starts: new_starts,
            entries: new_entries,
            ..
        },
    ) = (&old.kind, &new.kind)
    else {
        return None;
    };
    let after = starts
        .iter()
        .position(|&s| s > track)
        .unwrap_or(starts.len());
    entries.iter().skip(after).find_map(|e| {
        let i = new_entries.iter().position(|n| n == e)?;
        new_starts.get(i).copied()
    })
}

/// Shuffles `items` in place (Fisher–Yates) from `seed`, with a small PRNG (SplitMix64):
/// shuffles need variety, not cryptographic randomness, and a seed makes tests exact.
pub fn shuffle<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    for i in (1..items.len()).rev() {
        // Modulo bias is below 2^-40 for any list that fits in memory.
        let j = usize::try_from(next() % (i as u64 + 1)).unwrap_or(0);
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: i64, n: i64) -> NewBlock {
        NewBlock {
            kind: BlockKind::Album(id),
            tracks: (1..=n).map(|t| id * 10 + t).collect(),
        }
    }

    /// Album `id`'s block with exactly `tracks`.
    fn with(id: i64, tracks: &[i64]) -> NewBlock {
        NewBlock {
            kind: BlockKind::Album(id),
            tracks: tracks.to_vec(),
        }
    }

    fn songs(tracks: &[i64]) -> NewBlock {
        NewBlock {
            kind: BlockKind::Shuffle(None),
            tracks: tracks.to_vec(),
        }
    }

    /// The queue as album ids (shuffles as 0), and the current track id.
    fn shape(q: &Queue) -> (Vec<i64>, Option<i64>) {
        let ids = q
            .blocks()
            .iter()
            .map(|b| match b.kind {
                BlockKind::Album(a) => a,
                BlockKind::Shuffle(_) | BlockKind::Playlist { .. } | BlockKind::Track => 0,
            })
            .collect();
        (ids, q.current().map(|(_, t)| t))
    }

    /// Albums 1, 2, 3 queued, playing album 1 from its start.
    fn three() -> Queue {
        let mut q = Queue::default();
        q.play(vec![album(1, 3)], 0);
        q.add(vec![album(2, 2), album(3, 2)]);
        q
    }

    #[test]
    fn a_tap_replaces_only_the_current_block() {
        let mut q = Queue::default();
        q.play(vec![album(1, 3)], 1);
        assert_eq!(shape(&q), (vec![1], Some(12)));
        q.add(vec![album(2, 2)]);
        // Tapping track 3 of album 5: album 1 goes, album 2 stays after it (QUE-1).
        q.play(vec![album(5, 4)], 2);
        assert_eq!(shape(&q), (vec![5, 2], Some(53)));
        // A start past the end clamps to the last track.
        q.play(vec![album(6, 2)], 9);
        assert_eq!(shape(&q), (vec![6, 2], Some(62)));
        // Nothing to play: nothing changes.
        q.play(vec![], 0);
        q.play(vec![album(7, 0)], 0);
        assert_eq!(shape(&q), (vec![6, 2], Some(62)));
    }

    #[test]
    fn several_albums_played_go_in_as_one_block_each() {
        let mut q = three();
        q.play(vec![album(7, 2), album(8, 2)], 0);
        assert_eq!(shape(&q), (vec![7, 8, 2, 3], Some(71)));
    }

    #[test]
    fn play_next_goes_after_the_current_block_and_add_at_the_end() {
        let mut q = three();
        q.play_next(vec![album(7, 2), album(8, 1)]);
        assert_eq!(shape(&q), (vec![1, 7, 8, 2, 3], Some(11)));
        q.add(vec![album(9, 1)]);
        assert_eq!(shape(&q), (vec![1, 7, 8, 2, 3, 9], Some(11)));
        // Into an empty queue either becomes current, at its start.
        let mut q = Queue::default();
        q.play_next(vec![album(4, 2)]);
        assert_eq!(shape(&q), (vec![4], Some(41)));
        let mut q = Queue::default();
        q.add(vec![album(4, 2), album(5, 1)]);
        assert_eq!(shape(&q), (vec![4, 5], Some(41)));
    }

    #[test]
    fn a_renewal_keeps_the_place_of_a_track_queued_twice() {
        let mut q = Queue::default();
        let playlist = |tracks: Vec<i64>| NewBlock {
            kind: BlockKind::Playlist {
                id: 1,
                seed: None,
                part: Part::default(),
                albums: vec![false; tracks.len()],
                starts: (0..tracks.len()).collect(),
                entries: (0..tracks.len())
                    .map(|e| i64::try_from(e).unwrap())
                    .collect(),
            },
            tracks,
        };
        q.play(vec![playlist(vec![11, 12, 11])], 2);
        let id = q.blocks()[0].id;
        q.renew(id, Some(playlist(vec![11, 12, 11, 13])));
        assert_eq!(q.current().unwrap().0.track, 2);
        // Gone from its place: where it is now.
        q.renew(id, Some(playlist(vec![12, 11])));
        assert_eq!(q.current().unwrap().0.track, 1);
    }

    #[test]
    fn a_playlists_album_entries_play_with_album_gain() {
        let block = Block {
            id: 1,
            kind: BlockKind::Playlist {
                id: 7,
                seed: None,
                part: Part::default(),
                albums: vec![true, true, false],
                starts: vec![0, 2],
                entries: vec![1, 2],
            },
            tracks: vec![11, 12, 41],
        };
        assert_eq!(
            (0..4).map(|i| block.in_album(i)).collect::<Vec<_>>(),
            [true, true, false, false]
        );
    }

    #[test]
    fn a_shuffle_replaces_the_whole_queue() {
        let mut q = three();
        q.skip_next();
        q.replace(vec![songs(&[33, 11, 22])]);
        assert_eq!(shape(&q), (vec![0], Some(33)));
        assert!(!q.blocks()[0].in_album(0));
        // shuffle albums: one album block per album.
        q.replace(vec![album(3, 2), album(1, 3)]);
        assert_eq!(shape(&q), (vec![3, 1], Some(31)));
        assert!(q.blocks()[0].in_album(0));
        // An empty view: nothing changes.
        q.replace(vec![songs(&[])]);
        assert_eq!(shape(&q), (vec![3, 1], Some(31)));
    }

    #[test]
    fn a_finished_block_leaves_the_queue_and_the_next_follows() {
        let mut q = three();
        let (start, _) = q.current().unwrap();
        // What follows each track, across the block's end into the next (QUE-7).
        let order: Vec<i64> = q.upcoming(10).into_iter().map(|(_, t)| t).collect();
        assert_eq!(order, [11, 12, 13, 21, 22, 31, 32]);
        assert_eq!(q.upcoming(2).len(), 2);
        let (into_2, t) = q.after(Pos { track: 2, ..start }).unwrap();
        assert_eq!(t, 21);
        // Until playback gets there, album 1 stays.
        assert_eq!(shape(&q).0, [1, 2, 3]);
        // A track past the block's end isn't a place, nor one past the next block's start.
        assert!(!q.reached(Pos { track: 3, ..start }));
        assert!(!q.reached(Pos { track: 1, ..into_2 }));
        assert!(q.reached(into_2));
        assert_eq!(shape(&q), (vec![2, 3], Some(21)));
        // The old block is gone: its places no longer resolve.
        assert!(q.block(start).is_none());
        assert!(q.after(start).is_none());
        assert!(!q.reached(start));
        // The queue's last track has nothing after it.
        let (into_3, _) = q.after(Pos { track: 1, ..into_2 }).unwrap();
        q.reached(into_3);
        assert!(q.after(Pos { track: 1, ..into_3 }).is_none());
    }

    #[test]
    fn next_previous_and_next_album() {
        let mut q = three();
        assert!(!q.skip_previous());
        assert!(q.skip_next());
        assert!(q.skip_next());
        assert_eq!(shape(&q), (vec![1, 2, 3], Some(13)));
        assert!(q.skip_previous());
        assert_eq!(q.current().unwrap().1, 12);
        q.skip_next();
        // Past the block's end: into the next, and the finished block leaves.
        assert!(q.skip_next());
        assert_eq!(shape(&q), (vec![2, 3], Some(21)));
        // previous stays within the block: finished ones are gone.
        assert!(!q.skip_previous());
        // next album: the next block's start (QUE-9).
        assert!(q.next_album());
        assert_eq!(shape(&q), (vec![3], Some(31)));
        assert!(!q.next_album());
        q.skip_next();
        assert!(!q.skip_next());
        assert_eq!(shape(&q), (vec![3], Some(32)));
        // An empty queue does nothing.
        let mut e = Queue::default();
        assert!(!e.skip_next() && !e.skip_previous() && !e.next_album() && !e.skip_to(0));
        assert!(e.current().is_none() && e.upcoming(3).is_empty());
    }

    #[test]
    fn next_album_in_a_playlist_steps_to_its_next_entry() {
        let mut q = Queue::default();
        // Album 11-12, track 41, album 21-22; then album 3.
        q.play(
            vec![
                NewBlock {
                    kind: three_entries(),
                    tracks: vec![11, 12, 41, 21, 22],
                },
                album(3, 1),
            ],
            1,
        );
        assert!(q.next_album());
        assert_eq!(q.current().unwrap().1, 41);
        assert!(q.next_album());
        assert_eq!(q.current().unwrap().1, 21);
        // From its last entry: the next block.
        assert!(q.next_album());
        assert_eq!(shape(&q), (vec![3], Some(31)));
    }

    /// Playlist 7: album 11-12 (entry 1), track 41 (entry 2), album 21-22 (entry 3).
    fn three_entries() -> BlockKind {
        BlockKind::Playlist {
            id: 7,
            seed: None,
            part: Part::default(),
            albums: vec![true, true, false, true, true],
            starts: vec![0, 2, 3],
            entries: vec![1, 2, 3],
        }
    }

    /// Each block's tracks.
    fn tracks(q: &Queue) -> Vec<Vec<i64>> {
        q.blocks().iter().map(|b| b.tracks.clone()).collect()
    }

    #[test]
    fn play_next_in_a_playlist_goes_after_the_playing_entry() {
        let mut q = Queue::default();
        q.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            1,
        );
        q.add(vec![album(5, 1)]);
        let playing = q.current().unwrap().0;
        q.play_next(vec![album(8, 1)]);
        // The playlist's rest follows the album put next; the playing track stays current.
        assert_eq!(
            tracks(&q),
            [vec![11, 12], vec![81], vec![41, 21, 22], vec![51]]
        );
        assert_eq!(q.current().unwrap(), (playing, 12));
        let rest = &q.blocks()[2];
        assert_eq!(
            rest.kind,
            BlockKind::Playlist {
                id: 7,
                seed: None,
                part: Part::Except(vec![1]),
                albums: vec![false, true, true],
                starts: vec![0, 1],
                entries: vec![2, 3],
            }
        );
        assert!(!rest.in_album(0) && rest.in_album(1));
        let BlockKind::Playlist { part, starts, .. } = &q.blocks()[0].kind else {
            panic!("a playlist")
        };
        assert_eq!((part, starts.as_slice()), (&Part::Only(vec![1]), &[0][..]));
        // Into the rest, on its first entry: split again, the rest leaving out both.
        q.next_block();
        q.next_block();
        q.play_next(vec![album(9, 1)]);
        assert_eq!(tracks(&q), [vec![41], vec![91], vec![21, 22], vec![51]]);
        let BlockKind::Playlist { part, .. } = &q.blocks()[2].kind else {
            panic!("a playlist")
        };
        assert_eq!(part, &Part::Except(vec![1, 2]));
        assert_eq!(
            q.blocks()[0].kind,
            BlockKind::Playlist {
                id: 7,
                seed: None,
                part: Part::Only(vec![2]),
                albums: vec![false],
                starts: vec![0],
                entries: vec![2],
            }
        );
        // On the last entry there's nothing to split: straight after.
        q.next_block();
        q.next_block();
        q.play_next(vec![album(6, 1)]);
        assert_eq!(tracks(&q), [vec![21, 22], vec![61], vec![51]]);
        // Nothing put in splits nothing.
        q.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            0,
        );
        q.play_next(vec![album(4, 0)]);
        assert_eq!(tracks(&q)[0], [11, 12, 41, 21, 22]);
    }

    #[test]
    fn a_part_holds_its_entries_and_splits_after_the_heard_ones() {
        assert!(Part::All.holds(5));
        assert!(Part::Only(vec![5]).holds(5) && !Part::Only(vec![5]).holds(6));
        assert!(!Part::Except(vec![5]).holds(5) && Part::Except(vec![5]).holds(6));
        assert_eq!(
            Part::Only(vec![1, 2, 3]).split(&[1]),
            (Part::Only(vec![1]), Part::Only(vec![2, 3]))
        );
        assert_eq!(
            Part::Except(vec![1]).split(&[2]),
            (Part::Only(vec![2]), Part::Except(vec![1, 2]))
        );
    }

    #[test]
    fn a_playing_entry_removed_from_a_part_moves_on_not_back() {
        let mut q = Queue::default();
        q.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            2,
        );
        q.play_next(vec![album(8, 1)]);
        let part = q.blocks()[0].id;
        // Entry 2 (track 41, playing) removed: its part is just album 11-12, heard.
        q.renew(
            part,
            Some(NewBlock {
                kind: BlockKind::Playlist {
                    id: 7,
                    seed: None,
                    part: Part::Only(vec![1, 2]),
                    albums: vec![true, true],
                    starts: vec![0],
                    entries: vec![1],
                },
                tracks: vec![11, 12],
            }),
        );
        assert_eq!(tracks(&q), [vec![81], vec![21, 22]]);
        assert_eq!(q.current().unwrap().1, 81);
    }

    #[test]
    fn a_playing_album_entry_removed_goes_on_to_the_next_entry() {
        let mut q = Queue::default();
        q.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            1,
        );
        q.add(vec![album(8, 1)]);
        let id = q.blocks()[0].id;
        // Entry 1 (album 11-12, playing its last track) removed: on to track 41, not past it.
        let renewed = |tracks: Vec<i64>, starts, entries| NewBlock {
            kind: BlockKind::Playlist {
                id: 7,
                seed: None,
                part: Part::All,
                albums: vec![false; tracks.len()],
                starts,
                entries,
            },
            tracks,
        };
        q.renew(id, Some(renewed(vec![41, 21, 22], vec![0, 1], vec![2, 3])));
        assert_eq!(q.current().unwrap().1, 41);
        // Only a track of the playing entry gone (a rescan): on within it, as in an album.
        let mut r = Queue::default();
        r.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            3,
        );
        let rid = r.blocks()[0].id;
        r.renew(
            rid,
            Some(renewed(vec![11, 12, 41, 22], vec![0, 2, 3], vec![1, 2, 3])),
        );
        assert_eq!(r.current().unwrap().1, 22);
        // Entries 2 and 3 removed, another added: nothing after the playing entry is left,
        // so the playlist is done and the next block plays.
        q.renew(id, Some(renewed(vec![51], vec![0], vec![4])));
        assert_eq!(q.current().unwrap().1, 81);
    }

    #[test]
    fn the_queue_screens_play_next_splits_a_playlist_too() {
        let mut q = Queue::default();
        q.play(
            vec![NewBlock {
                kind: three_entries(),
                tracks: vec![11, 12, 41, 21, 22],
            }],
            2,
        );
        q.add(vec![album(5, 1), album(6, 1)]);
        let six = q.blocks()[2].id;
        q.move_next(&[six]);
        assert_eq!(
            tracks(&q),
            [vec![11, 12, 41], vec![61], vec![21, 22], vec![51]]
        );
        // Nothing selected: nothing moves or splits.
        q.move_next(&[]);
        assert_eq!(tracks(&q).len(), 4);
    }

    #[test]
    fn blocks_put_next_are_not_skipped_by_a_stale_place() {
        let mut q = three();
        q.skip_to(2);
        // The engine decoded ahead into album 2; then album 7 is put next.
        let (ahead, _) = q.after(q.current().unwrap().0).unwrap();
        q.play_next(vec![album(7, 1)]);
        assert!(!q.reached(ahead));
        assert_eq!(shape(&q), (vec![1, 7, 2, 3], Some(13)));
        // What follows now is album 7's start.
        let (next, t) = q.after(q.current().unwrap().0).unwrap();
        assert_eq!(t, 71);
        assert!(q.reached(next));
        assert_eq!(shape(&q), (vec![7, 2, 3], Some(71)));
    }

    #[test]
    fn skip_to_a_track_of_the_current_block() {
        let mut q = three();
        assert!(q.skip_to(2));
        assert_eq!(q.current().unwrap().1, 13);
        assert!(!q.skip_to(3));
        assert_eq!(q.current().unwrap().1, 13);
    }

    #[test]
    fn remove_and_move_blocks_in_the_queue_screen() {
        let mut q = three();
        q.add(vec![album(4, 1)]);
        let id = |q: &Queue, album: i64| {
            q.blocks()
                .iter()
                .find(|b| b.kind == BlockKind::Album(album))
                .unwrap()
                .id
        };
        // Moved next, in queue order; the current block stays first.
        let (a1, a3, a4) = (id(&q, 1), id(&q, 3), id(&q, 4));
        q.move_next(&[a4, a3, a1]);
        assert_eq!(shape(&q).0, [1, 3, 4, 2]);
        // Removing others leaves the current track alone.
        q.skip_next();
        q.remove(&[a4]);
        assert_eq!(shape(&q), (vec![1, 3, 2], Some(12)));
        // Removing the playing block skips to the next one's start.
        q.remove(&[a1]);
        assert_eq!(shape(&q), (vec![3, 2], Some(31)));
        q.remove(&[id(&q, 3), id(&q, 2)]);
        assert!(q.is_empty() && q.current().is_none());
        q.move_next(&[1]);
        assert!(q.is_empty());
    }

    #[test]
    fn a_restored_queue_clamps_its_track() {
        let q = Queue::restored(vec![album(1, 3), album(2, 1)], 7);
        assert_eq!(shape(&q), (vec![1, 2], Some(13)));
        let q = Queue::restored(vec![album(1, 0), album(2, 2)], 1);
        assert_eq!(shape(&q), (vec![2], Some(22)));
        assert!(Queue::restored(vec![], 3).is_empty());
    }

    #[test]
    fn shuffle_is_a_permutation_that_follows_its_seed() {
        let base: Vec<u32> = (0..100).collect();
        let mut a = base.clone();
        shuffle(&mut a, 1);
        let mut b = base.clone();
        shuffle(&mut b, 1);
        let mut c = base.clone();
        shuffle(&mut c, 2);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, base);
        a.sort_unstable();
        assert_eq!(a, base);
        // Nothing to shuffle.
        let mut one = [5];
        shuffle(&mut one, 3);
        shuffle::<u8>(&mut [], 3);
        assert_eq!(one, [5]);
    }

    #[test]
    fn a_renewed_block_keeps_the_current_song() {
        let mut q = Queue::default();
        q.play(vec![with(1, &[10, 11, 12]), with(2, &[20])], 1);
        let first = q.blocks()[0].id;
        let second = q.blocks()[1].id;
        // A track added before the current one: still on 11.
        q.renew(first, Some(with(1, &[9, 10, 11, 12])));
        assert_eq!(
            q.current().unwrap(),
            (
                Pos {
                    block: first,
                    track: 2
                },
                11
            )
        );
        // The current track gone: its place.
        q.renew(first, Some(with(1, &[9, 10, 12])));
        assert_eq!(q.current().unwrap().1, 12);
        // Regrouped into another album.
        q.renew(second, Some(with(3, &[20, 21])));
        assert_eq!(q.blocks()[1].kind, BlockKind::Album(3));
        // Gone: removed, and playback moves to the next block's start.
        q.renew(first, None);
        assert_eq!(
            q.current().unwrap(),
            (
                Pos {
                    block: second,
                    track: 0
                },
                20
            )
        );
        q.renew(second, Some(with(3, &[])));
        assert!(q.is_empty());
        // A block not queued: nothing.
        q.renew(99, None);
    }
}
