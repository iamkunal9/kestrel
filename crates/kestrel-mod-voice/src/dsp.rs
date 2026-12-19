//! Hand-rolled audio processing (ADR-0021, ADR-0003): downmix, resample to 16 kHz,
//! 50 ms RMS level for the HUD, and an energy gate that trims silence.

use std::collections::VecDeque;

/// Every engine takes 16 kHz mono f32.
pub const RATE: u32 = 16_000;

/// Average interleaved channels into `out` (appends).
pub fn downmix(interleaved: &[f32], channels: u16, out: &mut Vec<f32>) {
    let ch = usize::from(channels.max(1));
    if ch == 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let scale = 1.0 / ch as f32;
    out.extend(
        interleaved
            .chunks_exact(ch)
            .map(|f| f.iter().sum::<f32>() * scale),
    );
}

/// Streaming resampler to 16 kHz: a windowed-sinc low-pass (when downsampling) followed by
/// linear interpolation. For 48 kHz the output positions land exactly on every third
/// filtered sample, so it is a clean FIR decimator.
pub struct Resampler {
    step: f64,
    taps: Vec<f32>,
    history: VecDeque<f32>,
    /// Index of the next input sample (after filtering).
    n: u64,
    /// Position of the next output sample, in input-sample units.
    next: f64,
    prev: f32,
}

impl Resampler {
    pub fn new(in_rate: u32) -> Self {
        let in_rate = in_rate.max(1);
        let step = f64::from(in_rate) / f64::from(RATE);
        let taps = if in_rate > RATE {
            // Cut off a little below the output Nyquist (8 kHz).
            lowpass(48, 0.45 * f64::from(RATE) / f64::from(in_rate))
        } else {
            vec![1.0]
        };
        Self {
            step,
            history: VecDeque::from(vec![0.0; taps.len()]),
            taps,
            n: 0,
            next: 0.0,
            prev: 0.0,
        }
    }

    /// Resample `input` (mono) and append to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for &x in input {
            self.history.pop_front();
            self.history.push_back(x);
            let y = if self.taps.len() == 1 {
                x
            } else {
                self.history
                    .iter()
                    .zip(&self.taps)
                    .map(|(s, t)| s * t)
                    .sum()
            };
            let g = self.n as f64;
            while self.next <= g {
                let frac = (self.next - (g - 1.0)) as f32;
                out.push(if frac >= 1.0 {
                    y
                } else {
                    self.prev + (y - self.prev) * frac
                });
                self.next += self.step;
            }
            self.prev = y;
            self.n += 1;
        }
    }
}

/// Blackman-windowed sinc low-pass with unity DC gain. `cutoff` is a fraction of the
/// input sample rate (0..0.5).
fn lowpass(len: usize, cutoff: f64) -> Vec<f32> {
    use std::f64::consts::PI;
    let m = (len - 1) as f64;
    let mut taps: Vec<f64> = (0..len)
        .map(|i| {
            let x = i as f64 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let w = 0.42 - 0.5 * (2.0 * PI * i as f64 / m).cos()
                + 0.08 * (4.0 * PI * i as f64 / m).cos();
            sinc * w
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps.into_iter().map(|t| t as f32).collect()
}

fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
}

fn db(rms: f32) -> f32 {
    20.0 * (rms + 1e-9).log10()
}

/// HUD level in 0..1 from an RMS value: -60 dBFS → 0, 0 dBFS → 1.
pub fn level(rms: f32) -> f32 {
    ((db(rms) + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Emits one level per 50 ms window of 16 kHz audio (800 samples).
#[derive(Default)]
pub struct LevelMeter {
    sum_sq: f32,
    count: usize,
}

impl LevelMeter {
    pub const WINDOW: usize = (RATE / 20) as usize;

    pub fn push(&mut self, samples: &[f32], mut emit: impl FnMut(f32)) {
        for &s in samples {
            self.sum_sq += s * s;
            self.count += 1;
            if self.count == Self::WINDOW {
                emit(level((self.sum_sq / self.count as f32).sqrt()));
                self.sum_sq = 0.0;
                self.count = 0;
            }
        }
    }
}

const FRAME: usize = (RATE / 50) as usize; // 20 ms
const PAD_FRAMES: usize = 10; // 200 ms either side
const MIN_SPEECH_FRAMES: usize = 12; // ~250 ms

/// Energy gate: the noise floor is the 10th percentile of 20 ms frame energies; frames
/// more than 9 dB above it (clamped to -55..-38 dBFS) count as speech. Returns the
/// sample range to keep (speech ± 200 ms), or `None` if there is under ~250 ms of speech.
pub fn speech_range(pcm: &[f32]) -> Option<std::ops::Range<usize>> {
    let frames: Vec<f32> = pcm.chunks(FRAME).map(|f| db(rms(f))).collect();
    if frames.is_empty() {
        return None;
    }
    let mut sorted = frames.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let threshold = (floor + 9.0).clamp(-55.0, -38.0);
    let speech: Vec<usize> = (0..frames.len())
        .filter(|&i| frames[i] > threshold)
        .collect();
    if speech.len() < MIN_SPEECH_FRAMES {
        return None;
    }
    let first = speech[0].saturating_sub(PAD_FRAMES);
    let last = (speech[speech.len() - 1] + 1 + PAD_FRAMES).min(frames.len());
    Some(first * FRAME..(last * FRAME).min(pcm.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    fn resample(input: &[f32], rate: u32) -> Vec<f32> {
        let mut r = Resampler::new(rate);
        let mut out = Vec::new();
        // Feed in uneven chunks like an audio callback would.
        for chunk in input.chunks(437) {
            r.process(chunk, &mut out);
        }
        out
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn downmixes_stereo() {
        let mut out = Vec::new();
        downmix(&[1.0, 0.0, 0.5, 0.5], 2, &mut out);
        assert_eq!(out, [0.5, 0.5]);
    }

    #[test]
    fn output_length_matches_rate() {
        for rate in [48_000, 44_100, 16_000, 8_000] {
            let out = resample(&vec![0.0; rate as usize], rate);
            assert!(
                (out.len() as i64 - RATE as i64).abs() <= 2,
                "{rate}: {}",
                out.len()
            );
        }
    }

    #[test]
    fn passes_speech_band_and_preserves_dc() {
        for rate in [48_000, 44_100] {
            let out = resample(&sine(1_000.0, rate, 1.0, 0.5), rate);
            let p = peak(&out[800..]);
            assert!((p - 0.5).abs() < 0.03, "{rate}: 1 kHz peak {p}");
            let dc = resample(&vec![0.25; rate as usize], rate);
            assert!((dc[dc.len() - 1] - 0.25).abs() < 1e-3);
        }
    }

    #[test]
    fn rejects_content_above_8khz() {
        let out = resample(&sine(12_000.0, 48_000, 1.0, 0.5), 48_000);
        let p = peak(&out[800..]);
        assert!(p < 0.02, "12 kHz leaked with peak {p}");
    }

    #[test]
    fn passthrough_at_16k() {
        let input = sine(440.0, RATE, 0.1, 0.3);
        assert_eq!(resample(&input, RATE), input);
    }

    #[test]
    fn level_meter_emits_every_50ms() {
        let mut m = LevelMeter::default();
        let mut levels = Vec::new();
        m.push(&vec![0.0; 1_700], |l| levels.push(l));
        assert_eq!(levels, [0.0, 0.0]);
        m.push(&vec![1.0; 800], |l| levels.push(l));
        assert_eq!(levels.len(), 3);
        assert!(levels[2] > 0.9);
        assert!((level(0.001) - 0.0).abs() < 1e-3); // -60 dBFS
        assert!((level(0.0316) - 0.5).abs() < 0.01); // -30 dBFS
    }

    #[test]
    fn silence_is_rejected() {
        assert_eq!(speech_range(&vec![0.0; RATE as usize * 2]), None);
        let hiss: Vec<f32> = (0..RATE * 2)
            .map(|i| ((i * 7919 % 13) as f32 - 6.0) * 1e-4)
            .collect();
        assert_eq!(speech_range(&hiss), None);
        // A 100 ms blip is too short to be speech.
        let mut blip = vec![0.0; RATE as usize];
        blip[8_000..9_600].copy_from_slice(&sine(300.0, RATE, 0.1, 0.3));
        assert_eq!(speech_range(&blip), None);
    }

    #[test]
    fn trims_to_speech_with_padding() {
        let mut pcm = vec![0.0; RATE as usize * 3];
        let tone = sine(300.0, RATE, 1.0, 0.3);
        pcm[16_000..32_000].copy_from_slice(&tone);
        let r = speech_range(&pcm).expect("speech");
        assert_eq!(r, 16_000 - 3_200..32_000 + 3_200);
    }

    #[test]
    fn continuous_loud_audio_is_kept_whole() {
        let pcm = sine(300.0, RATE, 2.0, 0.3);
        assert_eq!(speech_range(&pcm), Some(0..pcm.len()));
    }
}
