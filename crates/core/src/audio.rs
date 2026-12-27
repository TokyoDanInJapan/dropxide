//! MilkDrop's sound analysis: a 512-band spectrum, and bass/mid/treb relative
//! to their own long-term averages.

use std::f32::consts::PI;

/// Samples per channel in one [`Sound`] (`fWaveform[2][576]`).
pub const WAVE_SAMPLES: usize = 576;
/// Spectrum bands per channel.
pub const BANDS: usize = 512;
const FFT_SIZE: usize = BANDS * 2;

/// One frame of analysed audio.
#[derive(Clone)]
pub struct Sound {
    /// Left and right waveform, -1..1.
    pub wave: [[f32; WAVE_SAMPLES]; 2],
    /// Left and right spectrum for custom waves, in MilkDrop's units.
    pub spectrum: [[f32; BANDS]; 2],
    /// Bass, mid, treb: about 1 at the track's typical level.
    pub now: [f64; 3],
    /// The same, smoothed (`bass_att` and so on).
    pub att: [f64; 3],
    /// Treble before it is made relative. Wave mode 3 uses this.
    pub raw_treb: f64,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            wave: [[0.0; WAVE_SAMPLES]; 2],
            spectrum: [[0.0; BANDS]; 2],
            now: [1.0; 3],
            att: [1.0; 3],
            raw_treb: 0.0,
        }
    }
}

/// Turns raw samples into [`Sound`]s, tracking averages between frames.
#[derive(Default)]
pub struct Analyser {
    avg: [f64; 3],
    long_avg: [f64; 3],
    frames: u32,
}

/// Convert a per-frame decay rate defined at 30 fps to the actual frame rate.
fn rate_at(rate: f64, fps: f64) -> f64 {
    rate.powf(30.0 / fps)
}

impl Analyser {
    /// Analyse the latest [`WAVE_SAMPLES`] samples of each channel.
    pub fn update(&mut self, wave: [[f32; WAVE_SAMPLES]; 2], fps: f64) -> Sound {
        let fps = fps.clamp(10.0, 500.0);
        // custom waves see a slightly softened spectrum of each channel, while
        // bass, mid and treb come from the left channel alone
        let soften = |w: &[f32; WAVE_SAMPLES]| {
            std::array::from_fn(|i| 0.5 * (w[i] + w[i.saturating_sub(1)]))
        };
        let spectrum = wave.each_ref().map(|w| analyse(&soften(w)));
        let left = analyse(&wave[0]);
        let mut s = Sound {
            wave,
            spectrum,
            ..Default::default()
        };
        for i in 0..3 {
            // each band covers a sixth of the spectrum; the top half is unused
            let range = BANDS * i / 6..BANDS * (i + 1) / 6;
            let imm = left[range].iter().sum::<f32>() as f64;
            if i == 2 {
                s.raw_treb = imm;
            }

            // fast attack, slower release
            let r = rate_at(if imm > self.avg[i] { 0.2 } else { 0.5 }, fps);
            self.avg[i] = self.avg[i] * r + imm * (1.0 - r);
            let r = rate_at(if self.frames < 50 { 0.9 } else { 0.992 }, fps);
            self.long_avg[i] = self.long_avg[i] * r + imm * (1.0 - r);

            if self.long_avg[i] >= 0.001 {
                s.now[i] = imm / self.long_avg[i];
                s.att[i] = self.avg[i] / self.long_avg[i];
            }
        }
        self.frames = self.frames.saturating_add(1);
        s
    }
}

/// The spectrum of one channel. MilkDrop works on samples of -128..128, and
/// presets' scale factors assume the resulting magnitudes.
fn analyse(wave: &[f32; WAVE_SAMPLES]) -> [f32; BANDS] {
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    for (i, w) in wave.iter().enumerate() {
        let j = i.reverse_bits() >> (usize::BITS - FFT_SIZE.trailing_zeros());
        let window = 0.5 - 0.5 * (2.0 * PI * i as f32 / WAVE_SAMPLES as f32).cos();
        re[j] = w * 128.0 * window;
    }
    let mut half = 1;
    while half < FFT_SIZE {
        for k in 0..half {
            let (s, c) = (-PI * k as f32 / half as f32).sin_cos();
            for a in (k..FFT_SIZE).step_by(half * 2) {
                let b = a + half;
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        half *= 2;
    }
    // quieten the bass and lift the treble, as MilkDrop's equaliser does
    std::array::from_fn(|i| {
        let eq = -0.02 * ((BANDS - i) as f32 / BANDS as f32).ln();
        eq * re[i].hypot(im[i])
    })
}

/// A reproducible test signal: a kick, a chord and a hi-hat at 120 bpm.
/// Returns the samples ending at `time` seconds.
pub fn test_signal(time: f64) -> [[f32; WAVE_SAMPLES]; 2] {
    let tone = |t: f64, f: f64| (t * f * std::f64::consts::TAU).sin();
    let at = |i: usize, c: usize| {
        let t = time + i as f64 / 44_100.0;
        let beat = t.rem_euclid(0.5);
        let hat = (t + 0.25).rem_euclid(0.5);
        let kick = tone(beat, 55.0) * (-beat * 12.0).exp() * 0.6;
        let chord = tone(t, 220.0) + tone(t, 277.2) + tone(t, [329.6, 440.0][c]);
        let noise = (tone(t, 9_973.0) * 43_758.547).fract();
        (kick + chord * 0.08 + noise * (-hat * 40.0).exp() * 0.15) as f32
    };
    std::array::from_fn(|c| std::array::from_fn(|i| at(i, c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32) -> [[f32; WAVE_SAMPLES]; 2] {
        [std::array::from_fn(|i| amp * (2.0 * PI * freq * i as f32 / 44_100.0).sin()); 2]
    }

    #[test]
    fn a_tone_peaks_in_its_own_band() {
        for freq in [1_000.0f32, 5_000.0, 12_000.0] {
            let s = analyse(&sine(freq, 0.5)[0]);
            let peak = (0..BANDS).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
            let want = freq / 44_100.0 * FFT_SIZE as f32;
            assert!((peak as f32 - want).abs() <= 2.0, "{freq} Hz: band {peak}");
        }
    }

    #[test]
    fn steady_sound_settles_at_one_and_a_jump_exceeds_it() {
        let mut a = Analyser::default();
        for _ in 0..2_000 {
            a.update(sine(1_000.0, 0.2), 60.0);
        }
        let s = a.update(sine(1_000.0, 0.2), 60.0);
        assert!((s.now[0] - 1.0).abs() < 0.01 && (s.att[0] - 1.0).abs() < 0.01);
        let s = a.update(sine(1_000.0, 0.6), 60.0);
        assert!(s.now[0] > 2.5 && s.att[0] > 1.0 && s.att[0] < s.now[0]);
    }

    #[test]
    fn silence_reads_as_one() {
        let s = Analyser::default().update([[0.0; WAVE_SAMPLES]; 2], 60.0);
        assert_eq!((s.now, s.att), ([1.0; 3], [1.0; 3]));
    }
}
