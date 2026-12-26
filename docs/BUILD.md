# Building Cliper

You need Windows, [Rust](https://rustup.rs), [Node](https://nodejs.org) 24 and the Visual Studio C++ tools.

## 1. Get FFmpeg

Download `ffmpeg-n8.1-latest-win64-lgpl-8.1.zip` from [FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) and unpack it into `vendor/ffmpeg-lgpl`.

## 2. Build

```sh
cd app
npm install
npm run tauri build
```

The installer ends up in `target/release/bundle/nsis`.

This leaves out the game hook. To build with it, see [game-hook](../crates/game-hook/README.md).

## YouTube

YouTube uploads need your own Google client:

1. Make a **Desktop app** client in the [Google Cloud Console](https://console.cloud.google.com/apis/credentials).
2. Turn on the YouTube Data API v3.
3. Save the client as `secrets/google-client.json`.

Git ignores that folder. Without the file, everything else still works.

## Tests

```sh
cd app && npm test    # interface
cargo test            # engine and app
```

`cargo test --release -p cliper-engine -- --ignored` also tests the real screen and sound. It flashes and ticks.

## Where things are

| Folder | |
| --- | --- |
| `app/src` | the dashboard, in Svelte |
| `app/src-tauri` | the program around it: games, clips, exports, uploads |
| `crates/engine` | the recorder |
| `crates/game-hook` | optional, records inside the game |
| `crates/cli` | recorder and speed test for the command line |

`CLIPER_HOME` puts settings and clips into a folder of your choice. Handy for testing.
