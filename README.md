# spotui

A keyboard-driven Spotify client for the terminal, written in Rust with
[ratatui](https://ratatui.rs) and [librespot](https://github.com/librespot-org/librespot).
It streams audio itself, so no Spotify app is needed.

> I built spotui for myself, the way I like it.

Unofficial: not affiliated with or endorsed by Spotify.

![Liked Songs playing](docs/liked-songs.png)

| | |
|---|---|
| ![An artist page](docs/artist.png) | ![Searching](docs/search.png) |

## Requirements

- **Spotify Premium**
- **macOS on Apple Silicon** (M1 or later) only

## Features and limits

spotui uses your own Spotify app in **Development Mode**, which restricts the Web
API.

- **Plays:** Liked Songs, your own and collaborative playlists, saved albums,
  followed artists and search results.
- **Not available:** others' playlists, Spotify's own (Discover Weekly, Daily
  Mix…), radio, recommendations, related artists, new releases and follower
  counts.
- Search returns 10 results per page, up to 1,000.
- Unavailable tracks are greyed out (except in albums).
- 320 kbps audio.
- No Spotify Connect: it can't control other devices.
- No queue yet: playback follows the list you started from.
- Likes from other apps appear as they happen. For playlist changes, run
  `:refresh`.

## Install

Download `spotui-macos-apple-silicon.tar.gz` from the
[latest release](https://github.com/lakarpusky/spotui/releases/latest), then in
that folder:

```sh
tar -xzf spotui-macos-apple-silicon.tar.gz
xattr -c spotui
./spotui
```

The binary isn't signed; `xattr -c` lets macOS open it. Move it onto your `PATH`
to run it from anywhere.

### Your own Spotify app

Free, and set up once.

1. Create an app at <https://developer.spotify.com/dashboard> (any name and
   description).
2. Add this redirect URI exactly: `http://127.0.0.1:8889/login`.
3. Select **Web API** and save.
4. Start spotui and paste the app's **Client ID** (no secret needed).

For an account other than the app owner's, add it under **User Management**
first.

The ID is saved after the first login. To change it, delete
`~/.config/spotui/client_id` or set `SPOTUI_CLIENT_ID`. If Spotify stops
accepting it, spotui asks for a new one on the next start. There are no scopes to
configure; you approve them at login.

## First run

```sh
spotui
```

There are two browser logins: your app (library and search) and librespot's
client ID (streaming; the only one Spotify accepts). Both are kept in the macOS
keychain. If macOS asks for access after an update, choose **Always Allow**.

To switch accounts, run `:logout` and sign out of Spotify in your browser. If
spotui closes before you can (no Premium), use `spotui --logout`. The Client ID
and settings are kept.

The next start resumes where you left off, song paused (Space plays). After
quitting from a search, it opens Liked Songs.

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

`Ctrl+Enter` needs the kitty keyboard protocol, else it opens the album. `←` `→`
move between albums on artist pages and change values in settings.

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

Library changes go one at a time: from a paste or script, only the first is sent.

### Remove

| Command | Removes |
|---|---|
| `:remove` | what's under the cursor (inside an album or an empty playlist, that one) |
| `:remove <name>` | a playlist, by full name |
| `:remove album:<name>` | a saved album |
| `:remove artist:<name>` | a followed artist |
| `:remove song:<name>` | a song from Liked Songs |
| `:remove song:<name> in:<playlist>` | a song from your own playlist |

Only things you added can be removed. Removing a playlist deletes it, so it needs
a second `Enter`.

### View and sort

| Command | Does |
|---|---|
| `:view:list` | songs with the artist below; artist page: one album per row |
| `:view:compact` | songs on one line, no artist |
| `:view:grid` | artist page: albums side by side (default) |
| `:col:album` | show / hide the album column (100+ columns wide) |
| `:col:time` | show / hide the time column |
| `:sort:<column>` | by title, album, artist or time; artist page: title or year |

Repeat a sort to reverse it, or add `:asc` / `:desc`; `:sort` alone resets. Long
lists sort what's loaded, and the rest slots in as you scroll.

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
| `:settings` | shuffle, repeat, layout, theme (dark or light), columns, cover style (non-default styles need Kitty graphics: Kitty, Ghostty, Rex; only Kitty inside tmux) |
| `:vol <0-100>` | set volume |
| `:play` `:pause` `:shuffle` `:repeat` | same as `Space`, `s` and `r` |
| `:logout` | delete saved logins and quit |
| `:q` `:quit` | quit |

## Files

In `~/.config/spotui`, readable only by you:

| File | Holds |
|---|---|
| `client_id` | your app's Client ID |
| `settings.json` | volume and settings |
| `session.json` | where you left off |
| `cache/` | cached API responses and album art; safe to delete |
| `rate_limits.json` | endpoints Spotify has blocked, and until when |
| `spotui.log` | the log (`RUST_LOG=spotui=debug` for more) |
| `lock` | stops a second copy from running |

## Development

```sh
cargo run --release
cargo clippy -- -D warnings
```

Don't run `cargo update`: librespot 0.8 needs `vergen` 9.0.6. If you hit a
`vergen_lib::entries::Add` error, pin it back:

```sh
cargo update -p vergen --precise 9.0.6
```

### Build from source

With [Rust](https://rustup.rs) installed:

```sh
git clone https://github.com/lakarpusky/spotui.git
cd spotui
cargo install --path . --locked
```

This installs to `~/.cargo/bin`. Without `--locked` the build may fail.

## Architecture

- **Unidirectional data flow:** keys, a 250 ms tick and player events become
  `Action`s. A pure core updates one state and returns `Effect`s, whose results
  come back as `Action`s.
- **Local playback order:** Spotify is never polled for what's playing.
- **Rate limiting:** calls are 300 ms apart, at most 20 per 30 s. Short limits
  get up to 3 retries, long blocks persist across restarts, and repeats come from
  disk.
- **No Web API SDK:** only the fields in use are deserialized, so Spotify removing
  others breaks nothing.
- **Swappable backend:** implement the `SpotifyApi` and `Player` traits.

---

[MIT license](LICENSE) · Crafted w/Sonnet 5.6
