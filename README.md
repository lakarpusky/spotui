# spotui

A commander-style terminal Spotify client — three keybind-driven panes
(library / tracks / now-playing), a search overlay, and a WinAmp-green bottom
bar. Rust + ratatui, with in-process librespot for audio and the Spotify Web
API (rspotify) for metadata and control.

Core goals: **simple, light, efficient.** Single loop-owned state, a pure
reducer, lazy paging, hexagonal ports so the backend is swappable.

## Requirements

- **Spotify Premium** (librespot streams only on Premium).
- Rust (stable) and your platform's audio dev libraries:
  - macOS: nothing extra (CoreAudio).
  - Linux: `libasound2-dev` and `pkg-config` (ALSA, for the rodio backend).
  - Windows: nothing extra (WASAPI).
- **Your own Spotify app** for the Web API (so its calls use a dedicated rate
  quota — the shared one returns `429 Too Many Requests`):
  1. Create an app at <https://developer.spotify.com/dashboard>.
  2. Add this redirect URI exactly: `http://127.0.0.1:8889/login`.
  3. Copy its **Client ID** into `SPOTUI_CLIENT_ID`.

Auth is split, the way spotify-player does it: the **streaming session** uses
librespot's keymaster id (the only id Spotify's access point accepts — no
registration, loopback on port 8888), and the **Web API** uses your app id
(your own quota). That means **two browser logins on first run**, one per id.

## Run (live — the real thing)

```sh
export SPOTUI_CLIENT_ID=<your app's client id>
cargo run --release
```

First launch opens the browser twice (session login on :8888, Web API login on
:8889) — approve both. The app registers itself as a Spotify Connect device
named **spotui** and plays through it.

## Keys

```
1 / 2 / 3   focus library / tracks / now-playing
Tab         cycle panes
↑ ↓ (k j)   move selection
Enter       play track / open playlist
Space       play / pause
n / p       next / previous
← → (h l)   seek ∓5s
+ / -       volume
s / r       shuffle / repeat
/           search      (Tab switches category, Esc closes)
:           command     (e.g. `new <name>` creates a playlist)
q           quit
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
  adapters/
    api.rs        live Web API (rspotify)              [feature: live]
    player.rs     in-process librespot Connect device  [feature: live]
    auth.rs       OAuth PKCE, one login, shared token   [feature: live]
    mock.rs       in-memory backend (compile-check/dev) [feature: mock]
  ui/             ratatui rendering + key mapping (pure)
  runtime.rs      owns AppState, drains one action channel, dispatches effects
  main.rs         terminal setup/teardown, wiring
```

**Flow is unidirectional:** keys, the 250ms render tick, and the 1s playback
poll all become `Action`s on one channel. The reducer mutates `AppState` and
returns `Effect`s; the runtime runs each effect on a task and feeds the result
back as another `Action`. Spawned tasks never touch state — that keeps the
single-owner invariant without locking the domain. Progress is extrapolated
between polls so the bar moves smoothly.

**Swapping the backend** is implementing two traits (`SpotifyApi`, `Player`);
nothing in `app/` changes.

## The `mock` feature

Builds an in-memory backend so the full UI/core/runtime compile and run with no
network, OAuth, or audio libraries — for development and CI only, never a real
backend:

```sh
cargo run --no-default-features --features mock
```

## Build pin (important)

`Cargo.lock` is committed on purpose. librespot's build script breaks against
the latest `vergen` (a transitive dep), so the lock pins `vergen = 9.0.6`, the
last version compatible with librespot 0.8's build script. Don't run
`cargo update` — it will un-pin `vergen` and the build will fail with a
`vergen_lib::entries::Add` trait error. If that ever happens, restore it with:

```sh
cargo update -p vergen --precise 9.0.6
```

## Notes / honest edges in this first version

- The live adapters target **rspotify 0.13** and **librespot 0.8**. The core,
  UI, mock build, *and the full live build* are compile-verified (type-checked
  against both crates); only the native-audio link step runs on your machine.
- Search queries Songs (tracks) for now; category tabs are wired, other
  categories return empty until mapped.
- "About the artist" uses follower count + genres (the Web API exposes no
  monthly-listener/bio field).
- `a` (add to queue) and playlist-add are wired as effects but not yet bound to
  keys — next small step.
