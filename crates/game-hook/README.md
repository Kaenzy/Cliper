# Game hook

Takes the picture inside the game instead of from the screen. This can save FPS on laptops with two graphics chips.

It's already in Cliper and **off by default**.

> [!WARNING]
> Anti-cheats can ban you for it. It can also crash a game. Don't use it on an account you care about.

## Turn it on

1. Open **Settings**, then **Games**
2. Turn on **Record games directly**
3. Press **Include** and pick your game
4. If Cliper asks for a restart, press **Restart**

That's it. All other games are recorded the normal way. If the hook doesn't work in a game, Cliper goes back to the normal way too.

## What works

| | |
| --- | --- |
| 64-bit OpenGL games, like Minecraft Java | yes |
| DirectX 11 and 12, Vulkan | not yet |
| 32-bit games, Store apps | no |

It's an experiment. So far it was only tested with a test game on one PC.

## Build it

First get Cliper building with [BUILD.md](../../docs/BUILD.md). Then, from the main folder:

```sh
node crates/game-hook/connect/prepare.mjs
```

It prints the command for the next step. Run that one inside `app`.

Tests: `sh crates/game-hook/testing/run.sh`

## Credits

The [game list](../../docs/game-list.txt) comes from Medal and isn't covered by Cliper's license. The hook uses [MinHook](https://github.com/TsudaKageyu/minhook) ([license](minhook-license.txt)).
