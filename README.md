# spotui

A keyboard-driven Spotify client for the terminal, written in Rust with
[ratatui](https://ratatui.rs) and [librespot](https://github.com/librespot-org/librespot).
It streams the audio itself, so you don't need the Spotify app open.

> I built spotui for myself, the way I like it.

This is an unofficial client, not affiliated with or endorsed by Spotify.

![Liked Songs playing](docs/liked-songs.png)

| | |
|---|---|
| ![An artist page](docs/artist.png) | ![Searching](docs/search.png) |

## Requirements

- **Spotify Premium** (required for streaming)
- **macOS on Apple Silicon** (M1 or later); no other platforms

## Features and limits

spotui runs on your own Spotify app, and personal apps are in **Development
Mode**, which restricts what the Web API returns.

- **You can play** Liked Songs, your own and collaborative playlists, saved
  albums, followed artists and search results.
- **Not available:** other users' playlists, Spotify's own playlists (Discover
  Weekly, Daily Mix…), radio, recommendations, related artists, new releases and
  follower counts.
- Search returns 10 results per page, up to 1,000.
- Unavailable tracks are greyed out (except inside albums).
- Audio streams at 320 kbps.
- No Spotify Connect, so it can't control other devices.
- No queue yet: playback follows the list you started from.
- Likes made in other apps show up while spotui is running. For playlist
  changes, run `:refresh`.

## Install

Download `spotui-macos-apple-silicon.tar.gz` from the
[latest release](https://github.com/lakarpusky/spotui/releases/latest), then run
this in the folder you saved it to:

```sh
tar -xzf spotui-macos-apple-silicon.tar.gz
xattr -c spotui
./spotui
```

The binary isn't signed, so `xattr -c` clears the quarantine flag that would stop
macOS from opening it. Move `spotui` somewhere on your `PATH` to run it from
anywhere.

### Your own Spotify app

spotui connects through a Spotify app that you register yourself. It's free, and
you only do it once.

1. Create an app at <https://developer.spotify.com/dashboard>. Any name and
   description will do.
2. Add this redirect URI exactly: `http://127.0.0.1:8889/login`.
3. Select **Web API** and save.
4. Start spotui and paste the **Client ID** from the app's settings. You don't
   need the client secret.

Using an account other than the app owner's? Add it under **User Management**
first.

The Client ID is saved after your first login. To change it, delete
`~/.config/spotui/client_id` or set `SPOTUI_CLIENT_ID`. If Spotify stops
accepting it (say, the app was deleted), spotui asks for a new one on the next
start.

There are no scopes to configure; you approve them in the browser when you log
in.

## First run

```sh
spotui
```

You'll log in twice in the browser: once for your library and search (through
your app), and once for streaming (through librespot's client ID, the only one
Spotify accepts for playback). Both logins are stored in the macOS keychain.
After an update, macOS may ask for keychain access again; choose **Always
Allow**.

To switch accounts, run `:logout` and sign out of Spotify in your browser. If
spotui closes before you get the chance (as with a non-Premium account), use
`spotui --logout` instead. Your Client ID and settings are kept.

On the next start, spotui picks up where you left off with the song paused; press
Space to play. If you quit from a search, it opens Liked Songs.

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

`Ctrl+Enter` requires a terminal with the kitty keyboard protocol; elsewhere it
just opens the album. On artist pages `←` `→` move between albums, and in
settings they change the value.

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

Library changes are applied one at a time. If several are pasted or scripted, only
the first is sent.

### Remove

| Command | Removes |
|---|---|
| `:remove` | what's under the cursor (inside an album or an empty playlist, that one) |
| `:remove <name>` | a playlist, by full name |
| `:remove album:<name>` | a saved album |
| `:remove artist:<name>` | a followed artist |
| `:remove song:<name>` | a song from Liked Songs |
| `:remove song:<name> in:<playlist>` | a song from your own playlist |

You can only remove things you've added. Removing a playlist deletes it, so you
confirm with a second `Enter`.

### View and sort

| Command | Does |
|---|---|
| `:view:list` | songs with the artist below; artist page: one album per row |
| `:view:compact` | songs on one line, no artist |
| `:view:grid` | artist page: albums side by side (default) |
| `:col:album` | show / hide the album column (100+ columns wide) |
| `:col:time` | show / hide the time column |
| `:sort:<column>` | by title, album, artist or time; artist page: title or year |

Run the same sort again to reverse it, or add `:asc` / `:desc`. `:sort` on its own
resets the order. On long lists only the loaded songs are sorted; the rest slot in
as you scroll.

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
| `:settings` | shuffle, repeat, layout, dark or light theme, columns and cover style. Cover styles other than the default need Kitty graphics (Kitty, Ghostty or Rex; only Kitty inside tmux) |
| `:vol <0-100>` | set volume |
| `:play` `:pause` `:shuffle` `:repeat` | same as `Space`, `s` and `r` |
| `:logout` | delete saved logins and quit |
| `:q` `:quit` | quit |

## Files

Everything lives in `~/.config/spotui`, readable only by you:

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

Avoid `cargo update`: librespot 0.8 only builds with `vergen` 9.0.6. If you hit a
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

This installs `spotui` to `~/.cargo/bin`. Keep `--locked`, or the build may fail.

## Architecture

- **Unidirectional data flow:** key presses, a 250 ms tick and player events
  become `Action`s. A pure core updates a single state and returns `Effect`s,
  whose results come back as more `Action`s.
- **Local playback order:** spotui decides what plays next and never polls Spotify
  for playback state.
- **Rate limiting:** Web API calls are spaced 300 ms apart, at most 20 per 30 s.
  Short limits are retried up to 3 times, long blocks persist across restarts, and
  repeat requests are served from disk.
- **No Web API SDK:** only the fields in use are deserialized, so Spotify removing
  others breaks nothing.
- **Swappable backend:** implement the `SpotifyApi` and `Player` traits.

## License

[MIT](LICENSE)

---

Crafted w/Sonnet 5.6
