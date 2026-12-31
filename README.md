# MilkDroxide

[![Test](https://github.com/TokyoDanInJapan/milkdroxide/actions/workflows/test.yml/badge.svg)](https://github.com/TokyoDanInJapan/milkdroxide/actions/workflows/test.yml)

A MilkDrop 2 music visualiser for the browser, written in Rust and compiled to WebAssembly. It draws with WebGPU and has no WebGL fallback.

> ⚠️ **Photosensitivity warning.** The visuals flash and change contrast rapidly. They can cause seizures in people with photosensitive epilepsy.

## Status

MilkDroxide plays MilkDrop 1 and 2 presets, including those with their own warp and composite shaders. If a shader does not compile, the preset plays with the default look and the page says so.

Presets blend into each other in a random pattern across the screen. Classic mode has MilkDrop's three patterns: a wipe, clouds and a circle. Enhanced mode adds eleven more, and never uses the same one twice running. The page changes preset every 16 to 26 seconds. To stay on one preset, open **Presets** and clear **Change automatically**, or press <kbd>A</kbd>. You can also choose a longer time there. For any other interval, add the seconds to the address, for example `?every=45`.

### Enhanced mode

Enhanced mode improves on MilkDrop's drawing and is the default. For Classic mode, which matches MilkDrop, clear **Enhanced** in **Settings** or add `?classic` to the address. So far Enhanced changes four things:

- **Lines and dots** have soft edges. They stay in proportion on high-resolution screens instead of becoming hair-thin.
- **The picture** is drawn at up to twice the resolution each way, to a limit of 3840 × 2160 pixels. Trails stay sharper and shapes have smoother edges.
- **Motion** follows smooth curves between the points where the preset works it out, instead of straight-sided triangles.
- **Changes of preset** have eleven more patterns: a spiral, a clock hand, a flower, a honeycomb, blinds, raindrops, ink, melting columns, a zoom, fans, and rings that the bass drives outwards. Their shapes are sharp, because each pixel changes over on its own. Some carry the picture along with them, and some have a thin line of soft light on the moving edge. To see one pattern every time, add its name to the address, for example `?transition=honeycomb`.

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
| Orrery | Planets on rings that spin on every axis like a gyroscope, each with its own notes, seen by a camera that circles them. Each beat sends a push out from the sun that turns the rings and hurries the planets |
| Rainy Window | Drops that change shape, pulse with the sound and bend the light of a city passing by, drawn with 97 custom shapes |
| Rose Window | A flight along a tunnel of stained glass, whose rings turn and open with different notes |
| Silk Attractor | 2,048 dots that follow an equation, lit as cloth that tumbles in 3D while the music wrings and ripples it |
| Slow Star | 3D noise wrapped round a star that changes shape, with flares made from the live sound wave and a corona made by feedback |
| Tide Pool | A reef that grows from blurred copies of the picture, under a tide with rings and foam |

To make more, use the `make-presets` skill in `.claude/skills` with Claude Code. The `check-flashing` skill measures how much presets flash, and helps to calm them. Their instructions and tools also work by hand.

### Frame rate

The page draws as fast as the screen by default. To save power, choose a limit in **Settings**.

Many older presets move by a fixed amount in each frame, so they run too fast on screens faster than 60 Hz. For that reason, the page limits presets that you add to 60 frames per second. To turn this off, clear **Limit presets that you add to 60** in **Settings**. The built-in presets run at the same speed on every screen.

### Equations

Presets control their motion with small programs. The page compiles these to WebAssembly as each preset loads, so that presets with long equations run faster. If that fails, it interprets them instead and says so.

### Glow

Tick **Glow** in **Settings**, or add `?glow` to the address, to make bright parts of the picture spread soft light. It works with Classic and Enhanced. It is added after the preset has drawn its picture, so it does not change how the preset develops.

On an HDR screen, Glow also shows highlights brighter than white, where MilkDrop cuts them off.

## Run it

You need Rust with the `wasm32-unknown-unknown` target, and Node.js.

```bash
scripts/build-web.sh     # the first run also builds wasm-bindgen
node scripts/serve.mjs   # then open http://localhost:8080
```

### Play music

Choose music on the start screen, or drop files or a whole folder on the page. **Music** shows the list of tracks, where you can add, remove and shuffle them. The bar at the bottom has the usual controls, and hides when you stop moving the pointer. Until you add music, a silent test signal moves the picture.

### Choose presets

**Presets** shows a picture of each preset. You can search the list, mark favourites with the star, and tick **Favourites only** to see and play only those.

To add your own, press **Add presets** or drop `.milk` files on the page. Some presets need particular images. The page names any that are missing. Add them in the same way, and the page matches them by file name.

**Add presets** can also load presets from GitHub. Choose one of the packs that [Milkslop](https://github.com/TokyoDanInJapan/milkslop) recommends, or give the address of any public repository, folder or `.milk` file. You can also drag a link onto the page. The browser fetches the list of files, then each preset as it plays. If a preset needs an image, the page looks for it in the pack, then in projectM's [texture pack](https://github.com/projectM-visualizer/presets-milkdrop-texture-pack). It asks GitHub for nothing until you load a pack or a link.

> ⚠️ Nobody has checked how much the presets in these packs flash. Some may flash far more than the built-in ones.

The browser remembers your settings, your language, your favourites and the packs that you load from GitHub. It does not keep files that you add from your device.

### Language

The page is in English and Japanese. It starts in the language that your browser prefers. To change it, use the button at the top of the start screen, or **Language** in **Settings**. You can also add `?lang=ja` or `?lang=en` to the address. The names of presets and the details of technical errors stay in English.

The Japanese text is in `web/ja.js`, listed by the English text that it replaces. If you add or change text on the page, change it there too. `check-web.mjs` fails if a translation is missing or no longer used.

### Keyboard

| Key | Action |
| --- | --- |
| <kbd>Space</kbd> | Play or pause the music |
| <kbd>N</kbd>, <kbd>P</kbd> | Next or previous preset |
| <kbd>A</kbd> | Change presets automatically, or stay on this one |
| <kbd>M</kbd>, <kbd>L</kbd>, <kbd>S</kbd> | Open or close Music, Presets or Settings |
| <kbd>F</kbd> | Full screen |
| <kbd>Esc</kbd> | Close a panel |

### Listen to other sound

The page can also follow sound that is already playing. Both buttons are on the start screen and under **Music**. It analyses the sound as it arrives, and does not record it or send it anywhere.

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

The page is at https://milkdroxide.hebberd.com, on Cloudflare Workers.

GitHub publishes it after every change to `main`, once all its checks pass. It needs a Cloudflare token:

1. In the Cloudflare dashboard, open **Account API tokens** and make a token. Give it the Workers **Editor** role for the `milkdroxide` Worker only.
2. Run `gh secret set CLOUDFLARE_API_TOKEN` and paste the token.
3. Run `gh secret set CLOUDFLARE_ACCOUNT_ID` and paste the account ID, which the Cloudflare dashboard shows.

If the **Publish** job cannot update the domain, also give the token **Workers Routes: Write** for the `hebberd.com` zone only.

A token for one Worker cannot make a new one. To publish your own copy for the first time, use `wrangler login` and `scripts/deploy.sh` as shown below. Then make the token.

If the token expires, the **Publish** job fails. Make a new token, then run the job again.

You can also publish from your own computer:

```bash
npm install --global wrangler
wrangler login
scripts/deploy.sh   # with CHROME set as in "Test it"
```

The script builds and tests the page, then publishes it to a Worker called `milkdroxide`. Anyone with the address can open the page. The script sends only the finished page and its licence, not the source code.

`wrangler.jsonc` sets the address. To publish your own copy, change it to a domain in your Cloudflare account. `web/_headers` sets the security headers, and `serve.mjs` sends the same ones. `web/_headers` also stops Cloudflare from adding its own scripts to the page.

## Test it

```bash
cargo test               # equations, audio and geometry, then pixels on a real GPU
scripts/coverage.sh      # how much of the code those tests run
node scripts/check-web.mjs   # the built page, in headless Chromium
scripts/check-equations.sh web/presets/*.milk   # after build-web.sh
cargo run --release -p milkdroxide-core --example shaders -- web/presets/*.milk
cargo run --release -p milkdroxide-render --example snapshot -- out 300 640x480 web/presets/*.milk
cargo run --release -p milkdroxide-render --example review -- out 480x270 web/presets/*.milk
cargo run --release -p milkdroxide-render --example flashes -- 640x360 web/presets/*.milk
```

GitHub runs these checks on every pull request and on `main`, except `shaders`, `snapshot`, `review`, `flashes` and `transitions`. It has no graphics card, so it draws the pixels in software.

`check-web.mjs` needs a Chromium with software WebGPU. Playwright's build works. Set `CHROME` to its path.

`coverage.sh` lists the lines that no test runs, and fails if the tests cover less than 95% of lines. Add `--html` for a page to browse. The figure leaves out code that runs only in a browser, which `check-web.mjs` and `check-equations.sh` test. The first run installs `cargo-llvm-cov` in `.tools`.

`check-equations.sh` plays each preset you name with its equations interpreted and compiled. It fails if the two differ in any way, and prints how long each takes. It also loads faulty presets that once crashed the page.

`shaders` compiles every shader in the presets you name and checks the result.

`review` draws each preset at several moments, with sound and in silence. It also measures how much the picture flashes and moves.

`flashes` measures how much of the picture flashes at the same time, with the test sound and with a much faster beat. The web accessibility guidelines (WCAG) allow 25%. Keep the columns `light`, `red` and `strict` below that. A result below the limit does not prove that a preset is safe.

`transitions` draws six moments of each way that one preset can replace another, and counts the flashes during the change by WCAG's rules. Run it with no arguments to see how to use it.

`snapshot` writes one PNG per preset. Put `--enhanced` first to use Enhanced mode, or `--enhanced=1` for its lines and motion without the extra resolution. Put `--glow` before that to add glow. Sound, time and random numbers are the same on every run, so you can compare pictures between versions. A few pixels can still vary on a busy GPU. If a picture differs, draw it again before you look for a cause.

`scripts/make-thumbnails.sh` draws the pictures in the list of presets. Run it after you add or change a built-in preset. It needs a GPU and ImageMagick.

## Layout

| Path | Contents |
| --- | --- |
| `crates/core` | Preset parser, equations, shader compiler, audio analysis and geometry. No GPU code. |
| `crates/render` | WebGPU renderer |
| `crates/web` | Browser bindings |
| `web` | The page |
| `.claude/skills` | How to make presets and check how much they flash, with tools |

## Licence

BSD 3-Clause. See `LICENSE` and `NOTICE`.
