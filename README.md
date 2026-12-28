# spotui

A Spotify player for the terminal, driven from the keyboard. It plays the audio
itself, so the Spotify app doesn't need to be open. Written in Rust with ratatui
and librespot.

> I made spotui for my own use, and liking.
> 
It's unofficial: not affiliated with or endorsed by Spotify.

![Liked Songs playing](docs/liked-songs.png)

## Screenshots

| | |
|---|---|
| ![An artist page](docs/artist.png) | ![An album opened from an artist page](docs/artist-album.png) |
| ![A saved album](docs/albums.png) | ![The settings page](docs/settings.png) |
| ![Searching](docs/search.png) | ![Search results opened as a list](docs/search-results.png) |

## Requirements

- **Spotify Premium**, needed to stream.
- **macOS**, the only system it's developed and used on. Linux is untested and
  needs a Secret Service keychain (GNOME Keyring, KWallet) to stay logged in.
  Without one you log in at every start.

## Install

Download the file for your computer from the
[latest release](https://github.com/lakarpusky/spotui/releases/latest):

| File | For |
|---|---|
| `spotui-macos-apple-silicon.tar.gz` | Macs with an M1 chip or later |
| `spotui-macos-intel.tar.gz` | Intel Macs |
| `spotui-linux-x86_64.tar.gz` | Linux (Ubuntu 22.04 or newer), untested |

Then, in the folder it was saved to:

```sh
tar -xzf spotui-macos-apple-silicon.tar.gz   # your file's name
xattr -c spotui                              # macOS only
./spotui
```

The app isn't signed, so without `xattr -c` macOS refuses to open it. To run it
from anywhere, move `spotui` to a folder on your `PATH`.

### Build from source

You need [Rust](https://rustup.rs), and on Linux `libasound2-dev` and
`pkg-config` (Debian and Ubuntu names).

```sh
git clone https://github.com/lakarpusky/spotui.git
cd spotui
cargo install --path . --locked
```

This puts `spotui` in `~/.cargo/bin`. Keep `--locked`, or the build may fail.

### Your own Spotify app

spotui uses a Spotify app that you create. It's free and set up once.

1. Create an app at <https://developer.spotify.com/dashboard>, with any name and
   description.
2. Add this redirect URI, exactly: `http://127.0.0.1:8889/login`.
3. Pick **Web API** and save.
4. Start spotui and paste the **Client ID** from the app's settings. It stays
   hidden as you paste. The client secret isn't needed.

Using an account other than the app owner's? Add it under **User Management**
first.

The ID is saved after the first login. To change it, delete
`~/.config/spotui/client_id`, or set `SPOTUI_CLIENT_ID`. If Spotify stops
accepting it (the app was deleted), spotui asks for a new one at the next start.

You don't set scopes in the dashboard. You approve them in the browser at login:

| Scope | Used to |
|---|---|
| `playlist-read-private`, `playlist-read-collaborative` | list playlists and their songs |
| `playlist-modify-private`, `playlist-modify-public` | create and remove playlists and songs |
| `user-library-read`, `user-library-modify` | see, like, save and remove songs and albums |
| `user-follow-read`, `user-follow-modify` | see, follow and unfollow artists |
| `streaming`, `user-read-email`, `user-read-private` | play audio |

## First run

```sh
spotui
```

Approve both browser logins: one for your library and search (your app), one for
streaming (librespot's, the only one Spotify allows). Both are kept in the system
keychain. After an update, macOS may ask for access: choose **Always Allow**.

To log in with another account, use `:logout`, or `spotui --logout` if spotui
closes before you can (an account without Premium), and sign out of Spotify in
your browser.

Next time, spotui starts where you left it, with the song paused (Space plays).
If you left from a search, it opens Liked Songs.

## Keys

```
1 / 2       focus the left panel / the main panel
[ ]         left panel: playlists, artists, albums
Tab         switch panels
↑ ↓ (k j)   move
Enter       play a song, or open a playlist, artist or album
P           artist page: play the album without opening it
Ctrl+Enter  same as P (kitty keyboard protocol only, else it opens the album)
Esc / ⌫     go back
< > (, .)   resize the left panel, when focused
Space       play / pause
n / p       next / previous
← → (h l)   seek 5s (artist page: move between albums; settings: change value)
+ / -       volume (spotui's own, not the system's)
s / r       shuffle / repeat (off, context, track)
R           reconnect or log in again, when spotui asks
g           go to the playing list
/           search (Tab: category, Esc: close)
:           command
?           show / hide keys
Ctrl-C      quit
```

## Commands

Type `:` first. Library changes go one item at a time: from a paste or a script,
only the first is sent.

```
new <name>        create a playlist
add <playlist>    add the song under the cursor (name, or its start)
like              like the song under the cursor, else the one playing
save              save the album picked or open
follow            follow the artist shown

remove            remove what's under the cursor (inside an album or an empty
                  playlist, remove that one)
remove <name>     remove a playlist by full name
remove album:<name> / artist:<name>
remove song:<name>                  from Liked Songs
remove song:<name> in:<playlist>    from your own playlist
                  Only what you added can be removed. A playlist is deleted,
                  so it asks for a second Enter.

go:artist / go:album   open the song's artist or album
refresh           retry a failed load, or get changes made in other apps
                  (once every 30 s at most)
settings          shuffle, repeat, layout, columns and cover style
                  (cover styles need Kitty graphics: Kitty, Ghostty, Rex)
view:list         songs with the artist below; artist page: one album per row
view:compact      songs on one line, no artist
view:grid         artist page: albums side by side (default)
sort:<column>     by title, album, artist or time; artist page: title or year.
                  Repeat to reverse, or add :asc / :desc. `sort` alone resets.
col:album         show / hide the album column (100+ columns wide)
col:time          show / hide the time column
vol <0-100>       set volume
play / pause
shuffle / repeat
logout            delete saved logins and quit
q / quit
```

Filters:

```
albums / singles / eps / compilations (comp)   artist page: one kind only
all                                            artist page: show everything
/<name>                                        keep names that match
/                                              clear the name filter
albums /<name>                                 both at once
```

## What it can and can't do

Personal Spotify apps run in **Development Mode**, which limits what they reach.

- **Plays:** Liked Songs, your own and collaborative playlists, saved albums,
  followed artists and search results.
- **Can't:** other users' playlists, Spotify's own playlists (Discover Weekly,
  Daily Mix…), radio, recommendations, related artists, new releases, follower
  counts.
- An artist page lists albums, then singles and EPs.
- Search loads 10 results at a time, up to 1000.
- Unavailable songs show in grey, except inside albums.
- Audio is 320 kbps.
- No Spotify Connect: it can't control other devices.
- No queue yet: the list you play from is what plays next.

## Files

All in `~/.config/spotui`, readable only by you:

| File | Holds |
|---|---|
| `client_id` | your app's Client ID |
| `settings.json` | volume and settings |
| `session.json` | where you left off |
| `cache/` | Spotify's replies and album art. Safe to delete |
| `rate_limits.json` | what Spotify has paused, and until when |
| `spotui.log` | the log (`RUST_LOG=spotui=debug` for more) |
| `lock` | allows only one running copy |

`:logout` keeps the Client ID and settings. To switch accounts, also sign out of
Spotify in your browser.

## Development

```sh
cargo run --release
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs the last three on Linux and macOS, plus `cargo audit`, on pushes to
`main` and on pull requests.

Don't run `cargo update`: librespot 0.8 needs `vergen` 9.0.6. If the build fails
with a `vergen_lib::entries::Add` error, restore it:

```sh
cargo update -p vergen --precise 9.0.6
```

## Architecture

```
src/
  app/            pure core: no I/O, no UI framework
    model.rs      entities, Playback, Loadable
    state.rs      AppState, Pane, Overlay, Paged<T>
    ports.rs      SpotifyApi and Player traits
    action.rs     Action (changes state) and Effect (I/O to run)
    reducer.rs    reduce(state, action) -> Vec<Effect>
    reducer/      its parts, by feature
    lookup.rs     finding items by name, for :remove
    filter.rs     all filters and filter commands
    settings.rs   settings and the settings page
    session.rs    where you left off
  adapters/
    api.rs        Web API calls
    auth.rs       OAuth and HTTP
    disk_cache.rs cached Web API replies
    player.rs     librespot player
    vault.rs      logins in the system keychain
    settings.rs   settings.json
    session.rs    session.json
  gate.rs         paces Web API calls
  ui/             drawing and key mapping
  runtime.rs      owns AppState and runs effects
  main.rs         terminal setup and wiring
```

- **One-way flow:** keys, a 250ms tick and player events become `Action`s. The
  reducer changes `AppState` and returns `Effect`s. Their results come back as
  `Action`s.
- **The reducer owns playback order.** Spotify is never polled for what's
  playing.
- **Rate limits:** calls are 300ms apart, at most 20 per 30s. A short limit is
  retried up to 3 times; a long block is remembered across restarts. Repeats come
  from the disk cache.
- **No Web API SDK:** only the fields used are read, so Spotify dropping others
  breaks nothing.
- **Another backend** means implementing `SpotifyApi` and `Player`.

## License

[MIT](LICENSE)

---

Crafted w/Sonnet 5.6
