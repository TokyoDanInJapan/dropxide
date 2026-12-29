---
name: make-presets
description: Design, draw, review and add original MilkDrop 2 presets for MilkDroxide. Use when asked to make, generate, improve or edit built-in presets in web/presets, or to convert a .milk file to readable source and back.
---

# Make presets

Make original presets that are beautiful, differ from each other, follow the music, and work in both MilkDroxide and MilkDrop 2.

The `.milk` files in `web/presets` are the source. Unpack them into a readable form to edit, then pack them again. Nothing is lost on the way.

## Tools

Run these from the root of the repository. Work in a temporary folder outside it, called `$W` here.

```bash
milk=.claude/skills/make-presets/scripts/milk.mjs
node $milk unpack $W/src "web/presets/MilkDroxide - Orrery.milk"   # writes readable .txt files
node $milk pack $W/milk $W/src/*.txt                               # writes .milk files

cargo build --release -p milkdroxide-render --example review --example snapshot
printf '%s\0' $W/milk/*.milk | xargs -0 -P4 -n1 target/release/examples/review $W/pictures 480x270
```

`review` draws one sheet per preset: 1.5, 10 and 25 seconds with a test sound, then 10 seconds in silence. It prints measurements, which its source explains. `snapshot` draws a single frame at any size. Compare nearby frames to judge motion.

## Readable form

Each section starts with its name in square brackets. Leave out the ones you do not need. `pack` adds the version lines, and switches on every wave, shape and shader that has a section.

| Section | Contents |
| --- | --- |
| `[settings]` | `key=value` lines, such as `fDecay=0.970` |
| `[init]`, `[frame]`, `[pixel]` | Equations for the start, each frame and each mesh point |
| `[warp]`, `[comp]` | HLSL, each with a `shader_body` |
| `[wave 0]` to `[wave 3]` | Settings without their prefix, such as `samples=512` |
| `[wave 0 init]`, `[wave 0 frame]`, `[wave 0 point]` | Equations for that wave |
| `[shape 0]` to `[shape 3]` | Settings, such as `num_inst=8` |
| `[shape 0 init]`, `[shape 0 frame]` | Equations for that shape, run for each instance |

Start each preset with a short comment that says how it works.

## Steps

1. **Plan the set.** Read the table of built-in presets in `README.md`. Choose looks, features and responses to music that the existing presets lack.
2. **Write the drafts** in the readable form. Pack them and run `review`.
3. **Look at every sheet** and correct obvious faults before you ask anyone else.
4. **Get two independent reviews** if other models are available. Ask one to edit a copy and redraw it. Ask the other for written comments only. Give both the rules below, the sheets and the faults you already know. Test each claim before you act on it, because reviewers make mistakes.
5. **Check the result yourself**, at the sizes and limits below.
6. **Add the presets.** Pack them into `web/presets`, which also updates `index.json`. Add a row for each to the table in `README.md`, and correct the number of presets above it. Run `scripts/make-thumbnails.sh` with the new files, to draw their pictures for the page's list.
7. **Run the project's checks:** `scripts/build-web.sh`, then `scripts/check-equations.sh web/presets/*.milk` and `node scripts/check-web.mjs`. `README.md` explains what they need.

## Rules

- **Write original work.** Do not copy or adapt code from other presets or from websites. The project has a BSD licence, and most presets have no licence.
- **Use only what MilkDrop 2 has:** `ps_3_0` HLSL and NSEEL2 equations. `review` must print no warnings. Keep shader loops short, because `ps_3_0` allows few instructions.
- **Name each file** `MilkDroxide - <Name>.txt`.
- **Do not flash.** Viewers may have photosensitive epilepsy. A beat can light part of the picture, but never all of it. Keep `step` below about 0.05 and `flash` below about 0.15. Then follow the `check-flashing` skill, which measures flashing by the web accessibility guidelines. Avoid regular, high-contrast stripes that move across much of the screen. These limits come from judgement. They do not prove that a preset is safe.
- **Let the music move things**, as well as change their brightness. Vary what triggers them: bass beats, mid notes, high notes, the waveform or the spectrum.
- **Show something in silence**, and never fade to black, fill with white or freeze.
- **Check small, large and tall screens:** 480x270, 1920x1080 and 360x640. At 1920x1080, aim for less than 8 ms a frame on a desktop GPU.

## Traps

- `%` works only on whole numbers. For the fraction of `v`, use `v - int(v)`.
- Scale every change per frame by `dt = min(60/fps, 4)`. Multiply steps by `dt`, and fade with `pow(0.9, dt)`. Otherwise the preset runs faster on faster screens.
- `aspectx` and `aspecty` in equations are the inverse of the ones in shaders.
- Custom waves are already corrected for the shape of the screen, but custom shapes are not. To draw both in the same place, with `size = aspectx*aspecty`:
  - for a wave, use `x = 0.5 + px/size; y = 0.5 + py/size;`
  - for a shape, use `x = 0.5 + px/aspecty; y = 0.5 + py/aspectx;`
- Equations for waves and shapes cannot see variables from `[frame]`. Pass values in `q1` to `q32`.
- `y = 1` is the top of the screen for waves and shapes. In shaders, `uv.y = 0` is the top.
- In shaders, `(uv - 0.5)*aspect.xy` gives a square coordinate system.
- `megabuf` belongs to one block of equations. Only `gmegabuf` shares values between waves, shapes and frames.
- Feedback blurs the picture a little in every frame. Draw anything that must stay sharp in the composite shader, or draw it again in each frame.
- Lines and dots stay a fixed number of pixels wide, and the blurred copies are sharper on large screens. A preset that glows at 480x270 can look dim at 1920x1080. Brighten thin things in proportion to `pixelsx` or `texsize`.
- If you scale a fade by `dt`, scale what each frame adds as well. Otherwise the brightness depends on the frame rate.
- In HLSL, `pow(x, 2)` is undefined when `x` is negative. Write `x*x`.
- `smoothstep` needs two different limits.
- `review` interprets equations, but the page compiles them. For presets with many wave points, `ms` is therefore too high. `check-equations.sh` gives the true cost.

## A beat to start from

```
[frame]
// a beat is bass well above its recent level
dt = min(60/fps, 4);
level = level + (bass - level)*(1 - pow(0.96, dt));
beat = above(bass, level*1.25 + 0.1)*above(time, last + 0.25);
last = if(beat, time, last);
pulse = max(pulse*pow(0.9, dt), beat);
q1 = pulse;
```

`pulse` jumps to 1 on each beat, then fades. To make a large area swell without a flash, ease towards it: `swell = swell + (pulse - swell)*(1 - pow(0.8, dt));`.
