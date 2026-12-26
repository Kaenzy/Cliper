# Recording games directly

An optional part of Cliper that takes the finished picture inside the game, on the graphics chip that
drew it. Without it, Windows brings every picture to the screen first, which on laptops with two chips
means a detour through the weak one. OBS and Medal call this a game capture or hook.

It is **off by default** and only ever touches games the person included. Everything belongs to this
folder, so it can be left out: see [Removing it](#removing-it).

Works with 64-bit games that draw with OpenGL, such as Minecraft Java Edition. Direct3D 11 and 12 are
not done yet. They, Vulkan, 32-bit games and Store apps are recognised or refused, and Cliper records
them the normal way.

## How it works

1. **Find the game.** The window has to fit an entry of the person's list (`link/src/rule.rs`).
2. **Get in.** Cliper places a message hook on the window's thread (`SetWindowsHookEx`), the documented
   way of Windows to load a DLL into another program. The DLL makes the same test from the inside, and
   the message hook is removed as soon as it has answered. No remote threads, no writing into the game
   from outside, no admin rights, nothing hidden. A refusal is accepted and there is no second way in.
3. **Ask the clock first.** The DLL places a detour on `wglSwapBuffers`. A picture that is not due costs
   a look at the clock and nothing else.
4. **Copy once, on the chip.** A due picture is copied into one of eight textures shared through
   `WGL_NV_DX_interop2`. Every texture has a state and every picture a number, so nobody ever sees a
   half-drawn one. When all are in use, the picture is left out and the game goes on.
5. **Record on the same chip.** Cliper records the normal way until pictures arrive, then changes over
   while running, and changes back when they stop.

After an error the DLL stops for good in that game. It stays loaded until the game ends, because
removing code that a thread may be running crashes. If Cliper is killed, the DLL notices within a second
and gives everything back within five. It does so one texture per picture, because all at once would
hold the game up for about ten milliseconds.

| Folder | What it does |
|---|---|
| `link` | What both sides share: the memory block, the states of the textures, the test for included games |
| `dll` | The part inside the game |
| `receiver` | The part inside Cliper: gets in, hands out pictures, searches the list, looks for anti-cheats |
| `games` | The list for the search, and the script that made it |
| `connect` | Everything that goes into Cliper itself |
| `testing` | A stand-in game, the tests and a comparison of the cost. Never shipped |

`receiver` does not know how a game draws. A DLL for Direct3D 11 or 12 has to fill the same block with
shared textures that `OpenSharedResource` can open, and nothing outside `dll` changes. Their format may
differ, the texture itself tells it.

## Which games

An entry has programs and, where the program alone says too little, window classes and parts of the
title. `java.exe` and other programs that run many things always need a title, and Java also a window of
the kind games use. So "Minecraft" fits the game with Fabric, Forge or OptiFine, but no server, no other
Java program, and none of the clients Lunar, Badlion, Feather, LabyMod and Solar. Those have entries of
their own. Parts of Windows never fit.

Before a game is included, the person gets a warning if

- files of an anti-cheat lie next to it (`receiver/src/caution.rs`). For entries from the search the
  place is not known yet, so this is looked up at the start of the game. Then the normal way is used
  until the person confirms.
- Medal records it without a hook, for reasons its list does not give,
- it is Lunar or Badlion, where players reported crashes with the similar capture of OBS.

Not every anti-cheat can be seen this way, and that Medal hooks a game does not mean that this hook is
safe there. The first warning says so for all games.

**Where the list comes from.** `games/games.tsv` was made from the game list that Medal ships with its
recorder (package 2651.4580.1). It is Medal's work and not covered by Cliper's licence. Taken over were
name, program, window class, title and whether Medal uses its hook. Left out were entries that are
switched off, 2,401 without a program, Store apps, and 23 too vague to match. 6,619 games remain.
`games/make.py` makes it again. Cliper also works with an empty file: including open programs and files
still does. The whole list in readable form: [game-list.txt](../../docs/game-list.txt).

## How it is connected

Cliper contains it only when built with the Cargo feature `game-hook`. Every place in Cliper that
belongs to it contains `game-hook`, `GameHook` or `hookGames`, or stands directly below a line that does:

- `Cargo.toml` leaves this folder out of the workspace, `crates/engine/Cargo.toml` and
  `app/src-tauri/Cargo.toml` have the feature.
- `crates/engine` compiles `connect/direct.rs` as its module `direct`. `engine/video.rs` asks it at every
  tick whether to take the pictures from the game.
- `app/src-tauri/src/hook.rs` answers the settings page, `app/src/views/GameHook.svelte`. Without the
  feature the settings have no field `hook`, and the page shows nothing of it.

**Two graphics chips.** Video encoders only start on the chip Windows puts first for a program, and that
is settled when the program starts. On laptops the screen usually hangs on the weak chip and games run on
the fast one. So Cliper puts the fast one first while games are included, and asks for one restart when
that changes. If a game turns out to run on the other chip, it notices and asks again. Until then it
records the normal way.

**Building.** Without anything extra, Cliper builds without the hook. With it:

```sh
node crates/game-hook/connect/prepare.mjs   # builds the DLL and prints the next command
cd app && npm run tauri build -- --features game-hook --config <path that was printed>
```

The DLL lies next to `cliper.exe` as a plain file with the version in its name. A running game keeps it
open, so an update has to bring a new name.

## Removing it

Leaving out the feature is enough for a Cliper without the hook. To remove the code as well:

1. Delete this folder, `app/src-tauri/src/hook.rs` and `app/src/views/GameHook.svelte`.
2. Search the project for `game-hook`, `GameHook` and `hookGames` and delete what was added there: each
   line that is found, and for a condition such as `#[cfg(feature = "game-hook")]` also what it stands
   above. Lines under `not(feature = "game-hook")` stay, without the condition.

Step 2 is needed: Cargo reads the entry of an optional dependency even when it is not used, and stops if
the folder is missing. Settings that were saved with the hook still load without it.

## Tests

```sh
sh testing/run.sh            # everything, about five minutes
sh testing/run.sh misses     # tests with this word in their name
sh testing/run.sh bench      # what it costs the game
```

They use a game of their own whose window is far outside the screen, without sound and without taking the
focus. Never try the hook on a real game with an account that matters.

Measured on 23 December 2026 with a Ryzen 7 7800X3D, an RTX 4060 Ti and Windows 11, at 1920 × 1080 and
60 fps. Other programs used 55 to 98 % of the graphics chip meanwhile, so small differences mean little.

| | Without | With the hook |
|---|---|---|
| Game limited by the processor | 211 fps | 207 to 208 fps |
| Game limited by the graphics chip | 517 to 535 fps | 516 to 535 fps |
| The same with all of Cliper recording (one version earlier), processor | 209 fps | 204 fps |
| The same with all of Cliper recording, graphics chip | 528 fps | 511 fps |

- A game at 60 fps: 600 of 600 pictures in ten seconds, and 180 of 180 in each of eight shifted phases.
- A picture that is not due costs 0.05 µs, and 0.002 µs while nobody records.
- Getting in holds the game up once: 11 ms in the middle of 40 fresh games, but 39 to 119 ms in four.
- When Cliper is killed, the longest picture is usually 11 to 17 ms. In a run while the computer was busy
  with other things it was 87 ms once.
- 2,370 starts and stops, 60 killed recorders and 30 killed games: no crash and no growing number of
  handles. The game needed 0.2 to 0.9 MB more memory after 40 killed recorders.
- A clip through Cliper's own engine: 272 pictures, none lost, repeated or unreadable.

What it saves on a laptop with two chips is **not measured**. The normal way could not be compared here,
because Windows delivers no pictures of a window outside the screen.

## Limits and risks

- A mistake here can crash the game, together with everything since its last save.
- An anti-cheat can take any foreign DLL for a cheat and ban the account. Nothing here hides the DLL or
  works around a protection, and nothing will.
- Other programs that also hook the game, such as overlays, can clash with it. An overlay that draws
  before this DLL gets its turn appears in the clip.
- The DLL is not signed, so a virus scanner may block or report it. Cliper then records the normal way.
- Some games show every picture twice. The second time is recognised by how soon it follows. In a game
  that needs almost no processor time per picture (0.007 ms in the test) that does not work, and old or
  empty pictures can get into the clip.
- On a computer with two chips, the change to the game's chip begins a new buffer once, a moment after the
  game starts. What was recorded before it cannot be saved in the same clip.
- Eight textures need about 66 MB of graphics memory at 1920 × 1080. With fewer, pictures were lost while
  the chip was busy.
- Not tried: a real game, Windows 10, an Intel or older NVIDIA chip, AMD's OpenGL, a real exclusive full
  screen, a restart of the graphics driver, and 32-bit games.

## Licences

The code here was written for Cliper. Nothing was taken from OBS or Medal, apart from the list described
above. It uses:

| | Licence | |
|---|---|---|
| [MinHook](https://github.com/TsudaKageyu/minhook) | BSD 2-Clause | Places the detours. Contains HDE by Vyacheslav Patkov, also BSD 2-Clause |
| [minhook](https://crates.io/crates/minhook) for Rust | MIT | with tracing (MIT), log and pin-project-lite (MIT/Apache 2.0) |
| [windows-rs](https://github.com/microsoft/windows-rs) | MIT/Apache 2.0 | |
| [serde](https://github.com/serde-rs/serde) | MIT/Apache 2.0 | Only in the recorder's part |
