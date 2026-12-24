# spotui

A terminal Spotify player driven from the keyboard. Your library is on the left,
the open list or artist on the right, and the player below it. It plays the
audio itself, so the Spotify app doesn't need to be running.

It's written in Rust with ratatui and librespot, and aims to be simple, light,
and sparing with calls to Spotify.

![Liked Songs playing](docs/liked-songs.png)

spotui is unofficial: it isn't affiliated with or endorsed by Spotify.

## Screenshots

| | |
|---|---|
| ![An artist page](docs/artist.png) | ![An album opened from an artist page](docs/artist-album.png) |
| ![A saved album](docs/albums.png) | ![The settings page](docs/settings.png) |
| ![Searching](docs/search.png) | ![Search results opened as a list](docs/search-results.png) |

## Requirements

- **Spotify Premium.** Streaming doesn't work without it.
- **macOS.** spotui is developed and used on macOS only. Linux should work but
  is untested, and nothing else is guaranteed to run. On Linux you also need:
  - `libasound2-dev` and `pkg-config` to build it (Debian and Ubuntu names);
  - a keychain that speaks the Secret Service (GNOME Keyring, KWallet) to stay
    logged in. Without one, spotui asks you to log in at every start.
- **Rust**, from <https://rustup.rs>.

## Install

```sh
git clone https://github.com/lakarpusky/spotui.git
cd spotui
cargo install --path . --locked
```

This puts `spotui` in `~/.cargo/bin`. Keep `--locked`: librespot doesn't build
with some newer versions of its dependencies.

### Your own Spotify app

spotui ships no Spotify app of its own: you use yours. It's free and set up
once.

1. Create an app at <https://developer.spotify.com/dashboard>. The name and
   description can be anything.
2. Add this redirect URI, exactly: `http://127.0.0.1:8889/login`.
3. Where it asks which APIs you'll use, pick **Web API**, and save.
4. Start spotui and paste the app's **Client ID**, found in the app's settings,
   when it asks. It isn't shown as you paste it. The client secret isn't needed.

To log in with a Spotify account other than the one that owns the app, add that
account under the app's **User Management** first.

There are no scopes to set in the dashboard: spotui asks for these when you log
in, and you approve them in the browser.

| Scope | Used to |
|---|---|
| `playlist-read-private`, `playlist-read-collaborative` | list your playlists and their songs |
| `playlist-modify-private`, `playlist-modify-public` | create playlists, add and remove songs, remove playlists |
| `user-library-read`, `user-library-modify` | see, like and save songs and albums, and remove them |
| `user-follow-read`, `user-follow-modify` | see, follow and unfollow artists |

The streaming login asks for `streaming`, `user-read-email` and
`user-read-private`.

The ID is saved once the login works, and isn't asked for again. To change it,
delete `~/.config/spotui/client_id`. `SPOTUI_CLIENT_ID`, when set, is used
instead.

## First run

```sh
spotui
```

The browser opens twice; approve both. One login is for your library and search,
through the app above. The other is for streaming, which Spotify allows only
through librespot's own id.

Both logins are kept in the system keychain, never in a file. macOS may ask you
to allow access after each new build: choose **Always Allow**.

spotui starts where you left it: the song is paused at the same second (Space
plays on), with the page, its cursor, sort and filters. After a search it opens
on Liked Songs.

## Keys

```
1           focus the library (left panel), whatever list it shows
2           focus the main panel
[ ]         switch the library list: playlists / artists / albums
Tab         switch between the library and the main panel
↑ ↓ (k j)   move selection
Enter       play track / open playlist, artist or album
P           artist page: play the album without opening it
Ctrl+Enter  same as P (needs a terminal with the kitty keyboard protocol;
            elsewhere it opens the album)
Esc / ⌫     back to the artist page an album was opened from, or the list :go left
< > (, .)   shrink / grow the library, while it has the focus
Space       play / pause
n / p       next / previous (p does nothing on the first track)
← → (h l)   seek ∓5s (on an artist page: move between albums; in the settings: change the value)
+ / -       volume ±5 (spotui's own, apart from the system volume)
s / r       shuffle / repeat (off → context → track)
R           reconnect to Spotify, when spotui says it couldn't by itself (logs in
            again in the browser if the saved login was rejected or expired)
g           go to the list that's playing (shown as "From …" in the player bar)
/           search      (Tab switches category, Esc closes)
:           command     (see below)
?           show / hide the keys (Esc also closes them)
Ctrl-C      quit
```

Commands (`:`). Those that change your library take one item each, one at a time: in a pasted or scripted run only the first is sent.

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
refresh         load again what the active panel couldn't load, or pick up changes made
                to your playlists and Liked Songs in other apps (every 30 s at most)
settings        shuffle, repeat, library width, both views' layouts, the columns
                and the covers' era (1985 pixels, 1995, today), on a page (Esc closes it). Eras
                need a terminal with Kitty graphics (Kitty, Ghostty, Rex); others show blocks
view:list       a track list with the artist under each title; an artist page's cards one per row
view:compact    one line per song, without the artist (track lists)
view:grid       an artist page's cards side by side (the default there)
sort:<column>   sort a playlist, album or Liked Songs by title, album, artist or time, or an
                artist page by title or year; the same command again reverses it, and
                :asc or :desc (sort:title:desc) sets the direction; sort alone gives
                Spotify's order back
col:album       hide the album column of a track list, or show it again
                (shown only in windows 100 columns or wider)
col:time        the same for the time column
vol <0-100>     set volume
play / pause
shuffle / repeat
q / quit
logout          delete your saved logins, then quit

On an artist page:
albums / singles / eps / compilations (comp)   show only that kind of release
all                                     show everything again
albums /<name>  both at once (any kind above, e.g. singles /live); albums / clears the name

In the focused panel (library list, track list, artist page):
/<name>         show only the items whose name holds it (any case)
/               show everything again
```

## What spotui can and can't do

spotui uses a Spotify app in **Development Mode**. Spotify grants full Web API
access only to commercial partners, so these limits apply to any personal
client. spotui lists only what it can open.

- **Plays:** Liked Songs, your own and collaborative playlists, saved albums,
  followed artists, and anything you find in search (songs, albums, artists).
- **Not available:** other users' playlists, Spotify's editorial and
  algorithmic playlists (Discover Weekly, Daily Mix…), radio and
  recommendations, related artists, new releases, follower counts.
- Opening an artist shows their page, titled like a playlist (name, ✓ if
  followed, release count): their albums, then singles & EPs. Enter opens
  one, Esc comes back; P or Ctrl+Enter plays it from its first track.
- Search fetches 10 results at a time; scrolling near the end loads the next
  10, up to 1000.
- Songs Spotify marks as unavailable are grey, except inside albums, where it
  doesn't say.
- Audio streams at 320 kbps.
- It isn't a Spotify Connect device, and doesn't control other devices.
- There's no queue of your own yet: the list you play from is what plays next.

## Files

Everything is in `~/.config/spotui`, which only you can open:

| File | Holds |
|---|---|
| `client_id` | the Client ID of your Spotify app |
| `settings.json` | the volume and what `:settings` changes |
| `session.json` | where you left off: the song, the list it plays from and the page |
| `cache/` | Spotify's replies and album art, so lists open without asking again. Safe to delete, but they're then read from Spotify again |
| `rate_limits.json` | what Spotify has paused for this app, and until when |
| `spotui.log` | the log. Start with `RUST_LOG=spotui=debug` for more |
| `lock` | held while spotui runs: only one copy can run at a time |

To log out, use `:logout`. It keeps your Client ID and settings. Your browser
may still be signed in to Spotify: sign out there to log in with another account.

## Development

```sh
cargo run --release
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

GitHub runs the last three, on Linux and macOS, plus `cargo audit`, on every push
to `main` and on pull requests.

Don't run `cargo update`. librespot 0.8 doesn't build with a newer `vergen`, so
`Cargo.toml` pins it to 9.0.6 and `Cargo.lock` is part of the repo. If the pin is
lost, the build fails with a `vergen_lib::entries::Add` error; restore it with:

```sh
cargo update -p vergen --precise 9.0.6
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
    reducer/      its parts, by feature: playback, paging, edits, …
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
  gate.rs         paces every Web API call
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

## License

[MIT](LICENSE)

---

Made w/ Love & Sonnet 5.6
