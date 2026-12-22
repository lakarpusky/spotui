# spotui

A commander-style terminal Spotify client — three keybind-driven panes
(library / tracks / now-playing), a search overlay, and a WinAmp-green bottom
bar. Rust + ratatui, with in-process librespot for audio and a small
hand-rolled reqwest client for the Spotify Web API (metadata and library).

Core goals: **simple, light, efficient.** Single loop-owned state, a pure
reducer, lazy paging, hexagonal ports so the backend is swappable.

## Requirements

- **Spotify Premium** (librespot streams only on Premium).
- Rust (stable) and your platform's audio dev libraries:
  - macOS: nothing extra (CoreAudio).
  - Linux: `libasound2-dev` and `pkg-config` (ALSA, for the rodio backend).
  - Windows: nothing extra (WASAPI).
- The Web API uses spotui's built-in Spotify app id. To use your own app
  instead (its own rate quota):
  1. Create an app at <https://developer.spotify.com/dashboard>.
  2. Add this redirect URI exactly: `http://127.0.0.1:8889/login`.
  3. Export its **Client ID** as `SPOTUI_CLIENT_ID`.

Auth is split, the way spotify-player does it: the **streaming session** uses
librespot's keymaster id (the only id Spotify's access point accepts — no
registration, loopback on port 8888), and the **Web API** uses your app id
(spotui's app, or yours via `SPOTUI_CLIENT_ID`). That means **two browser
logins on first run**, one per id.

## Run (live — the real thing)

```sh
cargo run --release
```

First launch opens the browser twice (session login on :8888, Web API login on
:8889) — approve both. Later runs reuse both logins, which are kept in the system
keychain (macOS Keychain, or the Secret Service on Linux) and never in a file.
After a rebuild macOS may ask you to allow access to the "spotui" entry; choose
Always Allow. With no keychain, spotui asks you to log in at every start.

spotui plays audio itself, in-process. It is not a Spotify Connect device and
doesn't control other devices.

## Keys

```
1           focus the library (left panel), whatever list it shows
2           focus the main panel
[ ]         switch the library list: playlists / artists / albums
Tab         switch between the library and the main panel
↑ ↓ (k j)   move selection
Enter       play track / open playlist, artist or album
Ctrl+Enter  artist page: play the album without opening it (needs a terminal
            with the kitty keyboard protocol; elsewhere it opens it)
Esc / ⌫     back to the artist page an album was opened from, or the list :go left
< > (, .)   shrink / grow the focused side pane
Space       play / pause
n / p       next / previous (p does nothing on the first track)
← → (h l)   seek ∓5s (on an artist page: move between albums; in the settings: change the value)
+ / -       volume ±5 (spotui's own, apart from the system volume)
s / r       shuffle / repeat (off → context → track)
R           fresh connection to Spotify (logs in again in the browser if the saved login was rejected)
g           go to the list that's playing (shown as "From …" in the player bar)
/           search      (Tab switches category, Esc closes)
:           command     (see below)
?           show / hide the keys (Esc also closes them)
Ctrl-C      quit
```

Commands (`:`). Those that change your library take one item each, one at a time: in a pasted or scripted run only the first is sent. The library edits need two permissions added in 0.10.0, so the first start after updating opens the browser to log in again once.

```
new <name>      create a playlist
add <playlist>  add the song under the cursor to a playlist, by its name or the start of it (any case)
like            like the picked song (else the one playing)
save            save the album picked on an artist page, or the open one
follow          follow the artist page shown
remove          remove what's under the cursor in the active panel: a playlist, album or artist, a song, an album on an artist page; inside an album, that album; inside an empty playlist, that playlist
remove <name>   remove a playlist by its full name (any case), from anywhere
remove album:<name> / artist:<name>   by full name, wherever the cursor is
remove song:<name>                 the same, out of Liked Songs
remove song:<name> in:<playlist>   out of one of your own playlists
                only what you added can be removed; a playlist takes a second Enter, since that deletes it
go:artist / go:album   open the artist or album of the song under the cursor (Esc comes back to it)
refresh         load again what the active panel couldn't load (every 30 s at most)
settings        shuffle, repeat, library width and audio quality, on a page (Esc closes it)
vol <0-100>     set volume
play / pause
shuffle / repeat
q / quit

On an artist page:
albums / singles / eps / compilations (comp)   show only that kind of release
all                                     show everything again
albums /<name>  both at once (any kind above, e.g. singles /live); albums / clears the name

In the focused panel (library list, track list, artist page):
/<name>         show only the items whose name holds it (any case)
/               show everything again
```

## Architecture

```
src/
  app/            pure core — no I/O, no UI framework
    model.rs      entities, Playback, Loadable
    state.rs      AppState (single, loop-owned), Pane, Overlay, Paged<T>
    ports.rs      SpotifyApi + Player traits (the swap points)
    action.rs     Action (mutates) + Effect (I/O to run)
    reducer.rs    reduce(): (state, action) -> Vec<Effect>, pure & sync
    lookup.rs     finding something added by its name (:remove album:<name> …)
    filter.rs     every filter: release types, names, the : filter commands
    settings.rs   what's kept between runs, and the settings page
  adapters/
    api.rs        Web API calls, minimal Wire* structs
    auth.rs       Web API OAuth + authed HTTP (reqwest)
    disk_cache.rs Web API answers kept on disk, with freshness rules
    player.rs     in-process librespot player
    vault.rs      both Spotify logins, in the system keychain
    settings.rs   settings.json, read at startup and written as it changes
  ui/             ratatui rendering + key mapping (pure)
  runtime.rs      owns AppState, drains one action channel, dispatches effects
  main.rs         terminal setup/teardown, wiring
```

**Flow is unidirectional:** keys, the 250ms render tick, and librespot player
events all become `Action`s. The reducer mutates `AppState` and returns
`Effect`s; the runtime runs each effect on a task and feeds the result back as
another `Action`. Spawned tasks never touch state — that keeps the single-owner
invariant without locking the domain.

**The reducer owns playback order.** Next/previous, shuffle and repeat are
decided in the reducer and the chosen track is loaded straight into librespot.
A track finishing (librespot's `EndOfTrack`) advances to the next one. The Web
API is never polled for playback state; progress is extrapolated locally.

**Rate limiting:** every Web API call passes one gate: 300ms spacing, at most
20 calls per 30s, background work only when idle. A short 429 is retried at most
3 times; a quota block is saved and respected until it lifts, across restarts.
Repeat requests are answered from a disk cache.

**No typed Web API SDK.** Responses are parsed into small `Wire*` structs that
hold only the fields used, so Spotify dropping a field doesn't break us.

**Swapping the backend** is implementing two traits (`SpotifyApi`, `Player`);
nothing in `app/` changes.

## Build pin (important)

librespot's build script breaks against the latest `vergen` (a transitive dep),
so `Cargo.toml` pins `vergen = "=9.0.6"`, the last version compatible with
librespot 0.8. `Cargo.lock` is not tracked. Don't run `cargo update` — if the
pin is lost, the build fails with a `vergen_lib::entries::Add` trait error.
Restore it with:

```sh
cargo update -p vergen --precise 9.0.6
```

## What spotui can and can't do

spotui is a personal player built on a Spotify app in **Development Mode**.
Spotify grants full Web API access only to commercial partners, so these
limits apply to any personal client. spotui lists only what it can open; the
full breakdown is in `tasks/00-product.md`.

- **Plays:** Liked Songs, your own and collaborative playlists, saved albums,
  followed artists, and anything you find in search (songs, albums, artists).
- **Not available:** other users' playlists, Spotify's editorial and
  algorithmic playlists (Discover Weekly, Daily Mix…), radio and
  recommendations, related artists, new releases, follower counts.
- Opening an artist shows their page, titled like a playlist (name, ✓ if
  followed, release count): their albums, then singles & EPs. Enter opens
  one, Esc comes back; Ctrl+Enter plays it from its first track.
- Search fetches 10 results at a time; scrolling near the end loads the next
  10, up to 1000.
- One Spotify app serves up to 5 accounts (added under User Management).
- The volume is spotui's own: it doesn't move the system volume, or follow it.
- The volume and the settings are kept between runs in
  `~/.config/spotui/settings.json`. Audio quality (160 or 320 kbps, 160 unless
  changed) applies from the next start.
- Built on **librespot 0.8**. No user queue yet.
