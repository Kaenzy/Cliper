<div align="center">

<img src="docs/banner.png" alt="Cliper" width="100%">

<br><br>

[![Download](https://img.shields.io/github/v/release/Kaenzy/Cliper?style=for-the-badge&label=Download&color=3DD68C&labelColor=15171A)](https://github.com/Kaenzy/Cliper/releases/latest)
![Windows](https://img.shields.io/badge/Windows-10_·_11-3DD68C?style=for-the-badge&labelColor=15171A)
![Size](https://img.shields.io/badge/Size-46_MB-3DD68C?style=for-the-badge&labelColor=15171A)
[![License](https://img.shields.io/badge/License-MIT--0-3DD68C?style=for-the-badge&labelColor=15171A)](LICENSE)

<br>

<img src="docs/clips.png" alt="Your clips" width="90%">

</div>

A small game clipper. Something good happens, you press **F8**, it's saved.

## Install

1. Get `Cliper-Setup.exe` from [Releases](https://github.com/Kaenzy/Cliper/releases/latest)
2. Run it. If Windows warns you, press **More info**, then **Run anyway** (the installer isn't signed)
3. Press **Start** and play

> [!NOTE]
> Cliper is still new, so there can be bugs. Found one? [Tell me](https://github.com/Kaenzy/Cliper/issues).

## Keys

| Key | |
| --- | --- |
| `F8` | save the last 30 seconds |
| `Ctrl` `F8` | start / stop recording |
| `Alt` `F8` | mute your mic |

They work inside games. Change them in Settings.

## What it does

**Clip** · 5 seconds to 20 minutes back, up to 1080p60<br>
**Sound** · game and mic on their own tracks<br>
**Edit** · split, trim, crop, volume per track<br>
**Export** · MP4, MKV, WebM, MOV, GIF, or small enough for Discord<br>
**Share** · a link that deletes itself after 1 hour to 3 days

<div align="center"><img src="docs/editor.png" alt="The editor" width="90%"></div>

## Privacy

No account, no ads, no telemetry, no watermark. Clips stay on your PC until you press Share.

## Game hook

Some laptops lose a lot of FPS while recording. The hook can help: it takes the picture inside the game.

It's **off by default** and only touches games you add. For now it works with 64-bit OpenGL games, like Minecraft Java.

> [!WARNING]
> Anti-cheats can ban you for it. Don't use it in games with anti-cheat.

[Game list](docs/game-list.txt) · [How it works](crates/game-hook/README.md)

## Build it yourself

See [BUILD.md](docs/BUILD.md). YouTube uploads need your own Google key, so the download comes without them.

## License

Free to use, change and share. FFmpeg and the other libraries keep [their own licenses](app/src-tauri/installer/licenses.txt). The game list comes from Medal and isn't covered by the license.

<sub>Not affiliated with Medal or any game.</sub>
