//! Measures how much of the picture flashes at the same time, by the rules of
//! the web accessibility guidelines (WCAG 2.3.1).
//!
//! Usage: `flashes <width>x<height> <preset>...`
//!
//! It plays each preset for 15 seconds with the test sound, then with the same
//! sound more than twice as fast (270 beats a minute), and prints the worse.
//!
//! A change counts when a pixel's relative luminance moves by 10% or more and
//! the darker value is below 0.80, or when a saturated red changes by more than
//! 20 in (R - G - B) x 320. Two opposing changes make a flash. WCAG allows no
//! more than three flashes in a second over a quarter of any 10 degree field.
//! That field is taken to be a third of the picture's longer side across.
//!
//! The columns are percentages of the worst such field, so the limit is 25:
//!
//! - `light`: the most of it that brightens and darkens together, more than
//!   three times in a second. Parts that change the opposite way at the same
//!   time cancel out, as in a pattern that moves.
//! - `strict`: the same, but nothing cancels out. The larger of the two parts
//!   counts. A pattern that moves can make this high by chance.
//! - `any`: the most of it that flashes more than three times in the same
//!   second, in step or not. Fine moving detail makes this high.
//! - `red`, `strict`, `any`: the same for saturated red

#[path = "../tests/common/mod.rs"]
mod common;

use std::{collections::VecDeque, error::Error, fs, path::Path};

const SECONDS: usize = 15;
/// Changes this many frames apart count as one: a tenth of a second.
const TOGETHER: usize = 6;
/// The widest that a measured picture may be.
const WIDEST: u32 = 320;
/// How far apart the fields are that it looks at, in pixels.
const APART: usize = 6;
const TEMPOS: [f64; 2] = [1.0, 2.25];

/// Sums over any rectangle of a picture.
struct Sums {
    row: usize,
    sums: Vec<i32>,
}

impl Sums {
    fn new(w: usize, values: impl Iterator<Item = i32>) -> Self {
        let row = w + 1;
        let mut sums = vec![0; row];
        for (i, v) in values.enumerate() {
            if i % w == 0 {
                sums.push(0);
            }
            let n = sums.len();
            sums.push(v + sums[n - 1] + sums[n - row] - sums[n - row - 1]);
        }
        Self { row, sums }
    }

    fn field(&self, [x, y]: [usize; 2], [w, h]: [usize; 2]) -> i32 {
        let at = |x: usize, y: usize| self.sums[y * self.row + x];
        at(x + w, y + h) + at(x, y) - at(x + w, y) - at(x, y + h)
    }
}

/// Follows one measure, such as luminance.
struct Flashes {
    size: [usize; 2],
    field: [usize; 2],
    least: f32,
    range: Vec<[f32; 2]>,
    way: Vec<i8>,
    /// The frames in which each pixel changed, within the last second.
    when: Vec<VecDeque<usize>>,
    /// Which way each pixel changed, in each of the last few frames.
    recent: VecDeque<Vec<i8>>,
    /// For each field, how much more of it brightened than darkened, or the
    /// opposite, in each frame.
    net: Vec<Vec<f32>>,
    /// The larger of the two, below 0 if it darkened.
    larger: Vec<Vec<f32>>,
    any: f32,
    frame: usize,
}

impl Flashes {
    fn new([w, h]: [usize; 2], least: f32) -> Self {
        let side = w.max(h) / 3;
        let field = [side.clamp(1, w), (side * 3 / 4).clamp(1, h)];
        Self {
            size: [w, h],
            field,
            least,
            range: Vec::new(),
            way: vec![0; w * h],
            when: vec![VecDeque::new(); w * h],
            recent: VecDeque::new(),
            net: Vec::new(),
            larger: Vec::new(),
            any: 0.0,
            frame: 0,
        }
    }

    fn places(&self) -> Vec<[usize; 2]> {
        let to = |i: usize| (0..=self.size[i] - self.field[i]).step_by(APART);
        to(1).flat_map(|y| to(0).map(move |x| [x, y])).collect()
    }

    fn add(&mut self, values: &[f32], allowed: impl Fn(f32, usize) -> bool) {
        if self.range.is_empty() {
            self.range = values.iter().map(|v| [*v; 2]).collect();
        }
        self.frame += 1;
        let mut changes = vec![0; values.len()];
        for (i, v) in values.iter().copied().enumerate() {
            let [low, high] = &mut self.range[i];
            (*low, *high) = (low.min(v), high.max(v));
            let up = self.way[i] <= 0 && v - *low >= self.least && allowed(*low, i);
            let down = self.way[i] >= 0 && *high - v >= self.least && allowed(v, i);
            if up || down {
                self.way[i] = if up { 1 } else { -1 };
                self.range[i] = [v; 2];
                changes[i] = self.way[i];
                self.when[i].push_back(self.frame);
            } else if self.way[i] > 0 {
                // still rising, so the next fall starts from here
                *low = v;
            } else if self.way[i] < 0 {
                *high = v;
            }
            while self.when[i].front().is_some_and(|t| t + 60 <= self.frame) {
                self.when[i].pop_front();
            }
        }
        self.recent.push_back(changes);
        if self.recent.len() > TOGETHER {
            self.recent.pop_front();
        }
        let w = self.size[0];
        let sum = |i: usize| self.recent.iter().map(|c| c[i] as i32).sum::<i32>();
        let up = Sums::new(w, (0..values.len()).map(|i| (sum(i) > 0) as i32));
        let down = Sums::new(w, (0..values.len()).map(|i| (sum(i) < 0) as i32));
        // more than three flashes are at least eight changes
        let many = Sums::new(w, self.when.iter().map(|w| (w.len() >= 8) as i32));
        let area = (self.field[0] * self.field[1]) as f32;
        let places = self.places();
        self.net.resize(places.len(), Vec::new());
        self.larger.resize(places.len(), Vec::new());
        for (i, place) in places.iter().enumerate() {
            let [up, down] = [&up, &down].map(|s| s.field(*place, self.field) as f32 / area);
            self.net[i].push(up - down);
            self.larger[i].push(if up > down { up } else { -down });
            self.any = self.any.max(many.field(*place, self.field) as f32 / area);
        }
    }
}

/// The largest share that some field reaches both ways, in turn, more than
/// three times in some second.
fn in_step(fields: &[Vec<f32>]) -> f32 {
    let too_many = |share: f32| {
        fields.iter().any(|field| {
            let (mut way, mut when) = (0, VecDeque::new());
            field.iter().enumerate().any(|(frame, v)| {
                let now = (*v >= share) as i32 - (*v <= -share) as i32;
                if now != 0 && now != way {
                    way = now;
                    when.push_back(frame);
                }
                while when.front().is_some_and(|t| t + 60 <= frame) {
                    when.pop_front();
                }
                when.len() >= 8
            })
        })
    };
    let mut shares = (1..=100).rev().map(|n| n as f32 / 100.0);
    shares.find(|s| too_many(*s)).unwrap_or(0.0)
}

/// From the sRGB that a screen is sent to light.
fn linear(v: usize) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [size, presets @ ..] = &args[..] else {
        return Err("usage: flashes <width>x<height> <preset>...".into());
    };
    let (w, h) = size.split_once('x').ok_or("size must look like 640x360")?;
    let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
    let by = w.max(h).div_ceil(WIDEST);
    let small = [w / by, h / by].map(|v| v as usize);
    let table: Vec<f32> = (0..256).map(linear).collect();
    let gpu = common::gpu();
    println!("light strict any   red strict any  preset (percent, limit 25)");
    for path in presets {
        let name = Path::new(path).file_stem().ok_or("not a file")?.display();
        let text = String::from_utf8_lossy(&fs::read(path)?).into_owned();
        let mut worst = [0.0f32; 6];
        for tempo in TEMPOS {
            let mut o = common::Offscreen::new(gpu.clone(), &text, [w, h], false);
            o.engine.set_enhanced(true);
            o.renderer.set_detail(milkdroxide_render::ENHANCED_DETAIL);
            o.tempo = tempo;
            o.run(120);
            let mut light = Flashes::new(small, 0.1);
            let mut red = Flashes::new(small, 20.0);
            let mut saturated = vec![0usize; small[0] * small[1]];
            for frame in 1..=SECONDS * 60 {
                let image = o.run(1);
                let (mut lights, mut reds) = (Vec::new(), Vec::new());
                for (i, saturated) in saturated.iter_mut().enumerate() {
                    let (x, y) = (i % small[0] * by as usize, i / small[0] * by as usize);
                    let mut c = [0.0; 3];
                    for n in 0..(by * by) as usize {
                        let (dx, dy) = (n % by as usize, n / by as usize);
                        let at = ((y + dy) * w as usize + x + dx) * 4;
                        for (c, v) in c.iter_mut().zip(&image[at..]) {
                            *c += table[*v as usize] / (by * by) as f32;
                        }
                    }
                    let [r, g, b] = c;
                    lights.push(0.2126 * r + 0.7152 * g + 0.0722 * b);
                    reds.push((r - g - b).max(0.0) * 320.0);
                    if r / (r + g + b).max(1e-6) >= 0.8 {
                        *saturated = frame;
                    }
                }
                light.add(&lights, |darker, _| darker < 0.8);
                // one of the two colours must be saturated, so not long ago
                red.add(&reds, |_, i| saturated[i] > 0 && saturated[i] + 30 > frame);
            }
            let of = |f: &Flashes| [in_step(&f.net), in_step(&f.larger), f.any];
            let now = [of(&light), of(&red)].concat();
            for (w, n) in worst.iter_mut().zip(now) {
                *w = w.max(n * 100.0);
            }
        }
        let columns: String = worst.iter().map(|v| format!("{v:5.0} ")).collect();
        println!("{columns} {name}");
    }
    Ok(())
}
