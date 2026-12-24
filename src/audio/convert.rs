//! Fits a stream to what a sound card wants: another rate, other channels.
//!
//! Windows and macOS hand programs the card's own format, so a 24 kHz voice
//! has to become, say, 48 kHz stereo here. PipeWire does this by itself.
//! The test of the voice services uses it everywhere.

use std::f64::consts::PI;

use super::Spec;

/// Neighbouring input frames that shape one output frame.
const TAPS: usize = 48;
const PHASES: usize = 256;

pub struct Converter {
    from: Spec,
    rate: u32,
    /// Filter values for every sub-sample position, one row more than phases
    /// so that two neighbours can always be blended.
    filter: Vec<f32>,
    /// Input frames, interleaved, starting `TAPS / 2` before the position.
    buffer: Vec<f32>,
    /// Position between two input frames, counted in output frames.
    fraction: u32,
}

impl Converter {
    pub fn new(from: Spec, rate: u32) -> Self {
        // When going down, frequencies the new rate cannot carry are removed.
        let cutoff = (rate as f64 / from.rate as f64).min(1.0) * 0.96;
        let half = TAPS as f64 / 2.0;
        let mut filter = Vec::with_capacity((PHASES + 1) * TAPS);
        for phase in 0..=PHASES {
            let row: Vec<f64> = (0..TAPS)
                .map(|tap| {
                    let x = tap as f64 - (half - 1.0) - phase as f64 / PHASES as f64;
                    let sinc = if x == 0.0 { 1.0 } else { (PI * x * cutoff).sin() / (PI * x * cutoff) };
                    let edge = (x / half).clamp(-1.0, 1.0);
                    let window = 0.42 + 0.5 * (PI * edge).cos() + 0.08 * (2.0 * PI * edge).cos();
                    sinc * window
                })
                .collect();
            let sum: f64 = row.iter().sum();
            filter.extend(row.iter().map(|v| (v / sum) as f32));
        }
        let buffer = vec![0.0; (TAPS / 2 - 1) * from.channels as usize];
        Self { from, rate, filter, buffer, fraction: 0 }
    }

    /// Input frames needed before `frames` output frames can be made.
    pub fn wanted(&self, frames: usize) -> usize {
        let ahead = (self.fraction as u64 + frames as u64 * self.from.rate as u64) / self.rate as u64;
        (ahead as usize + TAPS).saturating_sub(self.buffer.len() / self.from.channels as usize)
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.buffer.extend_from_slice(samples);
    }

    /// Fill `out` and return how many input frames were used up. Missing
    /// input is silence.
    pub fn pull(&mut self, out: &mut [f32], channels: usize) -> usize {
        let from = self.from.channels as usize;
        let mut position = 0;
        let mut mixed = [0f32; 2];
        for frame in out.chunks_exact_mut(channels) {
            if self.from.rate == self.rate {
                for (channel, value) in mixed.iter_mut().enumerate().take(from) {
                    *value = self.buffer.get((position + TAPS / 2 - 1) * from + channel).copied().unwrap_or(0.0);
                }
            } else {
                let place = self.fraction as f32 * PHASES as f32 / self.rate as f32;
                let (row, blend) = (place as usize, place.fract());
                let near = &self.filter[row * TAPS..(row + 1) * TAPS];
                let next = &self.filter[(row + 1) * TAPS..(row + 2) * TAPS];
                for (channel, value) in mixed.iter_mut().enumerate().take(from) {
                    let start = position * from + channel;
                    let samples = self.buffer.get(start..).unwrap_or(&[]).iter().step_by(from);
                    *value = samples.zip(near.iter().zip(next)).map(|(s, (a, b))| s * (a + (b - a) * blend)).sum();
                }
            }
            let (left, right) = if from == 1 { (mixed[0], mixed[0]) } else { (mixed[0], mixed[1]) };
            match frame {
                [only] => *only = (left + right) / 2.0,
                [first, second, others @ ..] => {
                    (*first, *second) = (left, right);
                    others.fill(0.0);
                }
                [] => {}
            }
            self.fraction += self.from.rate;
            position += (self.fraction / self.rate) as usize;
            self.fraction %= self.rate;
        }
        let used = position.min(self.buffer.len() / from);
        self.buffer.drain(..used * from);
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, channels: u8, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                vec![(i as f32 * 440.0 * 2.0 * std::f32::consts::PI / rate as f32).sin() * 0.5; channels as usize]
            })
            .collect()
    }

    /// Convert in the uneven blocks a sound card asks for.
    fn convert(from: Spec, rate: u32, channels: usize, frames: usize) -> Vec<f32> {
        let input = tone(from.rate, from.channels, from.rate as usize);
        let mut converter = Converter::new(from, rate);
        let (mut fed, mut out) = (0, Vec::new());
        for block in [441, 512, 37, 1024].into_iter().cycle() {
            if out.len() / channels >= frames {
                return out;
            }
            let need = (converter.wanted(block) * from.channels as usize).min(input.len() - fed);
            converter.push(&input[fed..fed + need]);
            fed += need;
            let mut part = vec![0.0; block * channels];
            converter.pull(&mut part, channels);
            out.extend(part);
        }
        unreachable!()
    }

    #[test]
    fn tones_keep_their_pitch_and_shape() {
        for (from, to) in
            [(24_000, 48_000), (44_100, 48_000), (48_000, 44_100), (48_000, 48_000), (96_000, 48_000), (16_000, 44_100)]
        {
            let out = convert(Spec { rate: from, channels: 1 }, to, 2, to as usize / 2);
            let expected = tone(to, 2, out.len() / 2);
            // The start still contains the silence before the first sample.
            let worst = (400..out.len() - 400).map(|i| (out[i] - expected[i]).abs()).fold(0.0, f32::max);
            assert!(worst < 0.002, "{from} -> {to}: {worst}");
        }
    }

    #[test]
    fn channels_are_mapped() {
        let mut converter = Converter::new(Spec { rate: 48_000, channels: 2 }, 48_000);
        converter.push(&[0.2, 0.6].repeat(100));
        let mut six = [9.0; 6 * 4];
        assert_eq!(converter.pull(&mut six, 6), 4);
        assert_eq!(&six[..6], [0.2, 0.6, 0.0, 0.0, 0.0, 0.0]);
        let mut one = [0.0; 4];
        converter.pull(&mut one, 1);
        assert_eq!(one, [0.4; 4]);
        // Without input there is silence instead of old samples.
        let mut rest = vec![1.0; 400];
        converter.pull(&mut rest, 2);
        assert_eq!(rest[399], 0.0);
    }
}
