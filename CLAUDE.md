# CLAUDE.md

groovist: offline, album-first Android music player for local files and Android Auto. Rust
core, thin Kotlin shell, podist's Zune HD / Metro look. Distributed only through F-Droid.
Package ID: `io.github.groovist.app` (never change it). Minimum Android 12 (API 31).

## Read before working
The plan lives in `docs/`:

1. `Album player requirements.md` — requirement IDs (LIB-, PLY-, QUE-, …), Must/Should
2. `Album player design notes.md` — look, screens, data model, playback; decisions table
3. `Album player development roadmap.md` — milestones M0–M7, what each closes, exit criteria

Add docs as decisions are made during development (e.g. architecture, known issues). If the
plan and the code disagree, stop and update the plan (or ask) rather than drift.

The docs were drafted in a Claude web chat and can contain features the user never asked
for (it invented pull-down search and play history). If a requirement looks unmotivated,
ask before building it.

## Ground rules
- Logic lives in Rust. Kotlin only does what only the JVM can do.
- All Rust↔Kotlin calls go through UniFFI. No other JNI except a single init shim, as in podist.
- Audio callback thread: no allocation, no locks, no logging, no I/O, no panics.
- Decoding is in-app (PLY-3): no platform codecs (MediaCodec) on the playback path.
- The audio engine is **tonearm** (`~/dev/tonearm`, https://github.com/podist/tonearm; MIT,
  moved out of podist): crates `tonearm`, `tonearm-aaudio`, `tonearm-cpal`, a git dependency
  pinned by `Cargo.lock`. Change it there, on a tonearm branch, never fork it here. Its
  `docs/design.md` lists what groovist still needs from it ("Known gaps for groovist").
- **Licence:** MIT by default. GPL-3.0-or-later only for the crates/modules that depend on
  copyleft code; keep that boundary explicit and enforced by `cargo deny`. Every source file
  has an SPDX header.
- 100% free software. No proprietary dependencies, Google Play services, analytics, crash
  reporters or ad/attribution SDKs. Every build works from a clean checkout on F-Droid's
  build servers.
- Offline by default: no network request without online features on and a user action
  (PRV-2, PRV-3). Only MetaBrainz and Wikimedia hosts, plus LRCLIB for lyrics (PRV-5).
- No assumed folder layout: the user picks folders, the scanner walks them, albums group by
  tags (LIB-14, LIB-6, LIB-7). Never ask the user how their library is organised.
- All user-visible text lives in `strings.xml`, never hard-coded. It, and anything written for the
  user (store listing, README, plan docs), must pass `docs/Anti-voice.md`.

## Working process
- **Branches.** One branch per milestone task group (e.g. `m0-skeleton`). Never commit to
  `main` directly. Small commits, one per task where possible. Plan docs change in the same
  branch as the code that changes them.
- **Never push.** The user does all pushing; Claude never pushes and opens no PRs. `main`
  changes only by merging a closed-out branch.
- **Stop and ask; don't decide alone:**
  - anything that changes how a requirement behaves for the user
  - the plan and the code disagree, or a crate/API doesn't behave as the plan assumes
  - anything that would add a row to the design notes' decisions table
  Small, reversible implementation choices: make them and list them in the close-out summary.
- **Devices.** Claude drives the emulator and adb. The user runs physical-device, USB audio
  interface (PreSonus Studio 24c) and car checks from a short checklist Claude provides.
  Android Auto screenshots only in the Desktop Head Unit.

## Branch close-out (before every merge)
1. **Gates.** All must pass. Run `./scripts/gates.sh` as its own command,
   unpiped, and merge only in a later command after it has passed. Never pipe a gate into
   `grep`/`tail` and chain a merge: the pipe hides failures.
2. **Coverage.** Aim for near 100% line coverage; list every uncovered region with its reason.
3. **Code review.** `/code-review high` on the branch diff against `main`, plus a full
   read-through. Fix confirmed findings, re-run the gates.
4. **Plan in sync.** Roadmap boxes ticked, decisions recorded, docs match the code.
5. **Summary to the user:** what landed, gate results with numbers, review findings and how
   each was handled, choices made, anything surprising. If nothing needs the user's input,
   merge (`git merge --no-ff`), delete the branch and continue. Otherwise wait.

## Lint policy (as podist)
- `[workspace.lints]` in `rust/Cargo.toml`; clippy `all` + `pedantic`, `-D warnings`.
- `unwrap_used`, `expect_used`, `panic` denied outside tests.
- Suppress only with `#[expect(lint, reason = "...")]`, never a bare `#[allow]`.
- Kotlin: Android Lint with warnings as errors, plus ktlint.
