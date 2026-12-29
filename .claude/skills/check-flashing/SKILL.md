---
name: check-flashing
description: Measure how much MilkDrop presets flash against the web accessibility guidelines (WCAG 2.3.1), find the cause and calm them. Use when asked whether a preset or transition flashes, flickers or strobes, is safe for photosensitive viewers, or is too intense, and after adding or changing a preset in web/presets.
---

# Check presets for flashing

Viewers may have photosensitive epilepsy. Measure each new or changed preset, and calm any that go over the limit.

## Measure

Run these from the root of the repository.

```bash
cargo build --release -p milkdroxide-render --example flashes
printf '%s\0' web/presets/*.milk | xargs -0 -P4 -n4 target/release/examples/flashes 640x360
printf '%s\0' web/presets/*.milk | xargs -0 -P4 -n4 target/release/examples/flashes 360x640
```

Each preset plays for 15 seconds with the test sound, then with a beat of 270 a minute. The tool prints the worse result. All 20 presets take about a minute at each size.

Each number is a percentage of the worst 10 degree field of view. It is the most of that field that flashes more than three times in a second.

| Column | What it counts | Limit |
| --- | --- | --- |
| `light` | Parts that brighten and darken in step. Opposite changes cancel out | 25 |
| `strict` | The same, but nothing cancels out | 25 |
| `any` | Every pixel that flashes, in step or not. Moving detail makes this high | None |
| `red` and the two after it | The same three for saturated red | 25, 25, none |

- WCAG sets the limit of 25. `strict` is a cautious reading of it, and changes by a few points between similar versions. Aim for 20 or less.
- A high `any` is a reason to look at the preset, not a failure.

For the changes between presets, use the `transitions` example. It prints how to use it when you run it with no arguments.

## Find the cause

Unpack the preset with the converter from the `make-presets` skill. Make copies in a temporary folder with one part switched off in each, and measure them all at once. The part that lowers the numbers most is the cause.

| Common cause | What helps |
| --- | --- |
| A bright waveform line that jumps in every frame | Lower `wave_a` and `fWaveScale`, and raise `fWaveSmoothing` |
| Mirrors or tiles that repeat a flickering part | Calm the part that they repeat |
| Bright shapes that pass quickly | Lower the speed that the beat adds |
| Saturated red next to dark or blue | Move the red towards plum or amber |
| A large area that jumps on the beat | Ease it: `swell = swell + (pulse - swell)*(1 - pow(0.8, dt));` |

## Finish

1. Compare pictures of the old and new versions with the `review` example. The preset must keep its character.
2. Measure again at both sizes.
3. Follow the last two steps of the `make-presets` skill to install the preset and run the project's checks.

## What to tell the user

Give the numbers before and after. Say that the test sound is not real music, and that a result below the limit does not prove that a preset is safe. Never remove the photosensitivity warning from `README.md` or the page because of a good result.
