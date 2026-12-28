# spotui

A Spotify player for the terminal, driven from the keyboard. It plays the audio
itself, so the Spotify app doesn't need to be open, and follows your terminal's
light or dark background. Written in Rust with ratatui and librespot.

> I made spotui for my own use and liking.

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
- **A Mac with Apple Silicon** (M1 or later). Nothing else is supported.

## Install

Download `spotui-macos-apple-silicon.tar.gz` from the [latest release](https://github.com/lakarpusky/spotui/releases/latest).

Then, in the folder it was saved to:

```sh
tar -xzf spotui-macos-apple-silicon.tar.gz
xattr -c spotui
./spotui
```

The app isn't signed, so without `xattr -c` macOS refuses to open it. To run it
from anywhere, move `spotui` to a folder on your `PATH`.

### Build from source

You need [Rust](https://rustup.rs).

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

You don't set scopes in the dashboard; the browser asks you to approve them at
login.

## First run

```sh
spotui
```

Approve both browser logins: one for your library and search (your app), one for
streaming (librespot's, the only one Spotify allows). Both are kept in the system
keychain. After an update, macOS may ask for access: choose **Always Allow**.

To log in with another account, use `:logout`, or `spotui --logout` if spotui
closes before you can (an account without Premium), and sign out of Spotify in
your browser. `:logout` keeps the Client ID and settings.

Next time, spotui starts where you left it, with the song paused (Space plays).
If you left from a search, it opens Liked Songs.

## Keys

### Getting around

| Key | Does |
|---|---|
| `1` `2` | focus the left / main panel |
| `Tab` | switch panels |
| `[` `]` | left panel: playlists, artists, albums |
| `↑` `↓` or `k` `j` | move |
| `Enter` | play a song, or open a playlist, artist or album |
| `Esc` or `⌫` | go back |
| `g` | go to the playing list |
| `<` `>` or `,` `.` | resize the left panel, when focused |

### Playback

| Key | Does |
|---|---|
| `Space` | play / pause |
| `n` `p` | next / previous |
| `←` `→` or `h` `l` | seek 5 s |
| `+` `-` | volume (spotui's own, not the system's) |
| `s` `r` | shuffle / repeat (off, context, track) |
| `P` or `Ctrl+Enter` | artist page: play the album without opening it |

`Ctrl+Enter` needs the kitty keyboard protocol, else it opens the album. On an
artist page `←` `→` move between albums; in settings they change the value.

### Search and more

| Key | Does |
|---|---|
| `/` | search (`Tab`: category, `Esc`: close) |
| `:` | command |
| `?` | show / hide keys |
| `R` | reconnect or log in again, when spotui asks |
| `Ctrl-C` | quit |

## Commands

### Library

| Command | Does |
|---|---|
| `:like` | like the song under the cursor, else the one playing |
| `:save` | save the album picked or open |
| `:follow` | follow the artist shown |
| `:new <name>` | create a playlist |
| `:add <playlist>` | add the song under the cursor (name, or its start) |

Library changes go one item at a time: from a paste or a script, only the first
is sent.

### Remove

| Command | Removes |
|---|---|
| `:remove` | what's under the cursor (inside an album or an empty playlist, that one) |
| `:remove <name>` | a playlist, by full name |
| `:remove album:<name>` | a saved album |
| `:remove artist:<name>` | a followed artist |
| `:remove song:<name>` | a song from Liked Songs |
| `:remove song:<name> in:<playlist>` | a song from your own playlist |

Only what you added can be removed. Removing a playlist deletes it, so it asks
for a second `Enter`.

### View and sort

| Command | Does |
|---|---|
| `:view:list` | songs with the artist below; artist page: one album per row |
| `:view:compact` | songs on one line, no artist |
| `:view:grid` | artist page: albums side by side (default) |
| `:col:album` | show / hide the album column (100+ columns wide) |
| `:col:time` | show / hide the time column |
| `:sort:<column>` | by title, album, artist or time; artist page: title or year |

Repeat a sort to reverse it, or add `:asc` / `:desc`. `:sort` alone resets.

### Filter

| Command | Shows |
|---|---|
| `:/<name>` | names that match; `:/` clears |
| `:albums` `:singles` `:eps` `:compilations` or `:comp` | artist page: one kind only |
| `:all` | artist page: everything |
| `:albums /<name>` | both filters at once |

### App

| Command | Does |
|---|---|
| `:go:artist` `:go:album` | open the song's artist or album |
| `:refresh` | retry a failed load, or get changes made in other apps (once every 30 s) |
| `:settings` | shuffle, repeat, layout, columns, cover style (styles beyond the default need Kitty graphics: Kitty, Ghostty, Rex) |
| `:vol <0-100>` | set volume |
| `:play` `:pause` `:shuffle` `:repeat` | same as `Space`, `s` and `r` |
| `:logout` | delete saved logins and quit |
| `:q` `:quit` | quit |

## What it can and can't do

Personal Spotify apps run in **Development Mode**, which limits what they reach.

- **Plays:** Liked Songs, your own and collaborative playlists, saved albums,
  followed artists and search results.
- **Can't:** other users' playlists, Spotify's own playlists (Discover Weekly,
  Daily Mix…), radio, recommendations, related artists, new releases, follower
  counts.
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

## Development

```sh
cargo run --release
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Don't run `cargo update`: librespot 0.8 needs `vergen` 9.0.6. If the build fails
with a `vergen_lib::entries::Add` error, restore it:

```sh
cargo update -p vergen --precise 9.0.6
```

## Architecture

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
