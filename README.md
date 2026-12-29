# Cube

A speedcubing timer for Bluetooth smart cubes. It mirrors a GAN cube on screen as you turn it, records every solve move by move, breaks each solve down into its CFOP stages, and keeps track of which algorithms you actually use for each case.

![A solve being replayed, with its CFOP breakdown on the right](docs/replay.png)

## Features

**Timer**

- Random-state scrambles. With a cube connected, the scramble shows how far along you are and how to take back a wrong turn.
- Hold Space until the timer turns green, let go to start, press any key to stop.
- 15 seconds of inspection start by themselves when the scramble is finished.
- +2 and DNF are given automatically, with the reason recorded: long inspection, turning before the start, stopping before the cube is solved, or turning it just after the stop.
- Sessions with single, ao5 and ao12 (current and best) and the session mean.

**Live cube**

- A 3D cube follows the real one: every turn, and how it is held, from the cube's gyroscope.
- Solutions are written the way a person would write them: half turns, slices, wide turns and rotations instead of the raw stream of quarter turns.

**Solve analysis**

- Every solve is split into cross, each F2L pair, OLL and PLL, with time, turn count and TPS for each stage.
- Colour neutral. X-crosses, skips and two-look last layers are recognised.
- Each stage is labelled with its case: F2L 1–41 and OLL 1–57 by number, PLL by letter.
- Any solve can be replayed on the 3D cube: play, pause, step, change speed, or click a stage or a single turn to jump to it.

**Algorithms**

![The Algorithms tab: every PLL with how often it came up, and one case opened at the side](docs/algorithms.png)

- A table of every F2L, OLL and PLL case with a picture, how often it came up, mean and best time, turns and TPS, over all sessions.
- For each case, the distinct algorithms you have used for it, with figures for each. The same algorithm counts as the same however the cube was held or tilted.
- Write an algorithm down your own way, or add one you want to try. It is checked against the case before it is kept.
- Each algorithm comes with setup turns that bring its case up on a solved cube.
- Every time a case came up links back to the replay of that solve, at that moment.

## Requirements

- **A smart cube** that speaks the GAN "Gen4" Bluetooth protocol. It is developed and tested with a GAN 16 UI; the GAN 14 UI FreePlay and 12 UI Maglev use the same protocol but have not been tried. Without a cube the timer, scrambles and sessions still work, with nothing to analyse.
- **Linux with Bluetooth** (BlueZ). Other systems are untested.
- **A recent Rust toolchain.** The code uses the 2024 edition.
- **Build dependencies:** `pkg-config` and the D-Bus development headers (`libdbus-1-dev` on Debian and Ubuntu).
- **A GPU with Vulkan or OpenGL**, for the 3D cube.

## Install and run

```sh
git clone https://github.com/justinottesen/cube.git
cd cube
cargo run --release
```

With Nix, `nix-shell` first: [shell.nix](shell.nix) provides the build dependencies and the graphics libraries, which NixOS does not put where they would otherwise be found.

Turn Bluetooth on and turn a face of the cube to wake it. The app scans for it and connects by itself; the status bar shows when it has. Then hold the cube white on top and green towards you and press **H**, so that the picture is held the way you hold the cube.

If the cube connects but nothing decodes, the system is not reporting the cube's real Bluetooth address, which the protocol's encryption depends on. Pass it with `--mac AA:BB:CC:DD:EE:FF`.

### Keys

| Key | |
| --- | --- |
| Space | Hold until green and let go to start the timer. Any key stops it. |
| N | Another scramble |
| H | Set home: the cube is held white on top, green towards you |
| Left, Right | One step back or on in a replay |
| Home | Back to the start of the replay |
| Escape | Back to the timer |

### Options

| Option | |
| --- | --- |
| `--data FILE` | Keep solves in this file instead of the usual one |
| `--mac ADDRESS` | Decrypt with this address instead of the one the system reports |
| `--help` | Everything above, in the terminal |

There is also a command-line tracker that prints every turn and rotation as it happens, for checking the connection without the window: `cargo run --release --bin track`.

## Your data

Solves are kept in one SQLite file, `~/.local/share/cube/solves.db`. It holds what was observed: the time, the scramble, and every turn the cube reported with its timestamp. The written solution, the analysis and the algorithm statistics are worked out from those, so they improve for old solves as the program does.

## Acknowledgements

- The GAN protocol handling follows the MIT-licensed [gan-web-bluetooth](https://github.com/afedotov/gan-web-bluetooth) library.
- Scrambles come from [min2phase](https://crates.io/crates/min2phase).
- Cases are numbered as on the speedsolving.com wiki.
