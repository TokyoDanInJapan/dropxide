# MilkDroxide

[![Test](https://github.com/TokyoDanInJapan/milkdroxide/actions/workflows/test.yml/badge.svg)](https://github.com/TokyoDanInJapan/milkdroxide/actions/workflows/test.yml)

A MilkDrop 2 music visualiser for the browser, written in Rust and compiled to WebAssembly. It draws with WebGPU and has no WebGL fallback.

> ⚠️ **Photosensitivity warning.** The visuals flash and change contrast rapidly. They can cause seizures in people with photosensitive epilepsy.

## Status

MilkDroxide plays MilkDrop 1 and 2 presets, including those with their own warp and composite shaders. If a shader does not compile, the preset plays with the default look and the page says so.

Presets blend into each other as in MilkDrop, in a random pattern across the screen. The page changes preset every 16 to 26 seconds. To stay on one preset, clear **Change automatically**. To set your own interval in seconds, add `?every=60` to the address.

### Enhanced mode

Classic mode matches MilkDrop's drawing and is the default. Tick **Enhanced**, or add `?enhanced` to the address, to improve on it. So far it changes three things:

- **Lines and dots** have soft edges. They stay in proportion on high-resolution screens instead of becoming hair-thin.
- **The picture** is drawn at up to twice the resolution each way, to a limit of 3840 × 2160 pixels. Trails stay sharper and shapes have smoother edges.
- **Motion** follows smooth curves between the points where the preset works it out, instead of straight-sided triangles.

Some presets have a warp shader that compares pixels, or uses a blurred copy of the picture. Their patterns depend on the resolution, so these presets stay at the normal one. The few that also round colours to steps keep Classic's jagged lines, because their patterns grow from them. Presets that run below 50 frames per second for two seconds also return to it.

### Built-in presets

The page comes with twenty presets made for MilkDroxide, and starts with one of them at random. Each shows a different side of what MilkDrop presets can do:

| Preset | Features |
| --- | --- |
| Borealis | A composite shader that draws mountains from a recording of the track in `gmegabuf`, above a lake with waves |
| Cloud Tunnel | 3D noise and a loop in the warp shader |
| Echo Crater | A composite shader that traces a crater in 3D, while the warp shader rolls each sound outwards as a wall |
| Ferrofluid | A composite shader that traces a changing blob of magnetic liquid in 3D, with 150 points drawn out by 12 bands of the spectrum |
| Firefly Physics | 512 dots that keep their position and speed in `megabuf`, some of which burst into sparks, with motion vectors |
| Folded Glass | A kaleidoscope whose mirrors change with the mid notes |
| Fractal Weather | A Julia set with feedback |
| Hall of Lanterns | Six lanterns that contain the whole picture, and flip, turn and grow separately with their own notes |
| Ink Garden | Ink that soaks up light on white paper, carried by 2D noise |
| Iron Garden | Repeated shapes, lit as liquid metal, on twelve stems that grow with their own notes |
| Knot Theory | Custom waves drawn as knots in 3D, which change shape every eight beats |
| Midnight Drive | A composite shader that traces a road of tiles in 3D. The spectrum lights them, raises them and lowers them |
| Millennium | Fireworks over a river city that bounces and sways: custom waves carry 768 sparks, and each kick sets off a rocket |
| Negative Space | Cut paper made only from shapes, with no shaders or feedback |
| Orrery | Planets on rings that spin on every axis like a gyroscope, each with its own notes, seen by a camera that circles them. A spring moves the planets on at each beat |
| Rainy Window | Drops that change shape, pulse with the sound and bend the light of a city passing by, drawn with 97 custom shapes |
| Rose Window | A flight along a tunnel of stained glass, whose rings turn and open with different notes |
| Silk Attractor | 2,048 dots that follow an equation, lit as cloth that tumbles in 3D while the music wrings and ripples it |
| Slow Star | 3D noise wrapped round a star that changes shape, with flares made from the live sound wave and a corona made by feedback |
| Tide Pool | A reef that grows from blurred copies of the picture, under a tide with rings and foam |

To make more, use the `make-presets` skill in `.claude/skills` with Claude Code. Its instructions and tools also work by hand.

### Equations

Presets control their motion with small programs. The page compiles these to WebAssembly as each preset loads, so that presets with long equations run faster. If that fails, it interprets them instead and says so.

### Glow

Tick **Glow**, or add `?glow` to the address, to make bright parts of the picture spread soft light. It works with Classic and Enhanced. It is added after the preset has drawn its picture, so it does not change how the preset develops.

On an HDR screen, Glow also shows highlights brighter than white, where MilkDrop cuts them off.

## Run it

You need Rust with the `wasm32-unknown-unknown` target, and Node.js.

```bash
scripts/build-web.sh     # the first run also builds wasm-bindgen
node scripts/serve.mjs   # then open http://localhost:8080
```

Drop `.milk`, image or audio files on the page. Some presets need particular images. The page names any that are missing, and matches them by file name. A built-in test signal plays, silently, until you add audio.

### Listen to other sound

The page can also follow sound that is already playing. It analyses the sound as it arrives, and does not record it or send it anywhere.

- **Listen to a tab or computer** opens the browser's sharing window. Choose a tab and turn on its sound. Chrome on Windows, and recent versions on macOS, can also share the sound of the whole computer when you choose a screen. Chrome on Linux can only share a tab. Browsers on phones cannot share sound at all, so the page hides this button there.
- **Listen to a microphone or input** uses a microphone, a line-in socket or a virtual input.

On Linux, Chromium hides the computer's own output from pages. To listen to it, make a virtual input that copies it. This needs PulseAudio, or PipeWire with `pipewire-pulse`:

```bash
pactl load-module module-remap-source master="$(pactl get-default-sink).monitor" \
  source_name=milkdroxide source_properties=device.description=MilkDroxide
```

Then press **Listen to a microphone or input** and choose **MilkDroxide**. The input lasts until you log out or run `pactl unload-module module-remap-source`, which removes every input made this way. If you change speakers, remove it and make it again.

### WebGPU on Linux

Chromium enables WebGPU by default only on some Linux GPUs. If the page says that it cannot run, look at `chrome://gpu`.

## Publish it

```bash
scripts/deploy.sh   # after `vercel login`, and with CHROME set as in "Test it"
```

The script builds and tests the page, then publishes it to a Vercel project called `milkdroxide`. Anyone with the address can open the page. The script sends only the finished page and its licence, not the source code. `web/vercel.json` sets the security headers, and `serve.mjs` sends the same ones.

## Test it

```bash
cargo test               # equations, audio and geometry, then pixels on a real GPU
scripts/coverage.sh      # how much of the code those tests run
node scripts/check-web.mjs   # the built page, in headless Chromium
scripts/check-equations.sh presets/*.milk   # after build-web.sh
cargo run --release -p milkdroxide-core --example shaders -- presets/*.milk
cargo run --release -p milkdroxide-render --example snapshot -- out 300 640x480 web/presets/*.milk
cargo run --release -p milkdroxide-render --example review -- out 480x270 web/presets/*.milk
```

GitHub runs these checks on every push and pull request, except `shaders`, `snapshot` and `review`. It has no graphics card, so it draws the pixels in software.

`check-web.mjs` needs a Chromium with software WebGPU. Playwright's build works. Set `CHROME` to its path.

`coverage.sh` lists the lines that no test runs, and fails if the tests cover less than 95% of lines. Add `--html` for a page to browse. The figure leaves out code that runs only in a browser, which `check-web.mjs` and `check-equations.sh` test. The first run installs `cargo-llvm-cov` in `.tools`.

`check-equations.sh` plays each preset you name with its equations interpreted and compiled. It fails if the two differ in any way, and prints how long each takes.

`shaders` compiles every shader in the presets you name and checks the result.

`review` draws each preset at several moments, with sound and in silence. It also measures how much the picture flashes and moves.

`snapshot` writes one PNG per preset. Put `--enhanced` first to use Enhanced mode, or `--enhanced=1` for its lines and motion without the extra resolution. Put `--glow` before that to add glow. Sound, time and random numbers are the same on every run, so you can compare pictures between versions.

## Layout

| Path | Contents |
| --- | --- |
| `crates/core` | Preset parser, equations, shader compiler, audio analysis and geometry. No GPU code. |
| `crates/render` | WebGPU renderer |
| `crates/web` | Browser bindings |
| `web` | The page |
| `.claude/skills` | How to make presets, with tools |

## Licence

BSD 3-Clause. See `LICENSE` and `NOTICE`.
