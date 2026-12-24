//! Echo removal: takes what your speakers play out of your microphone.
//!
//! On laptop speakers the microphone hears the other people too. Noise cancellation keeps them,
//! because they are voices, and they hear themselves. Hush knows what the speakers play (the far
//! end), so WebRTC's echo canceller (AEC3, in plain Rust: the `sonora` crate) can subtract it.
//! It runs before the voice model, which would otherwise bend the echo out of recognition, and
//! only while a session is open.
//!
//! The canceller finds the delay between the speakers and the microphone itself, but only if both
//! streams advance together. Speakers that play nothing deliver nothing, so [`Canceller`]
//! bridges a pause with silence until the bus tells how long it was.
use super::bus::{Reader, Subscription, RATE};
use eyre::{eyre, Result};
use hush_core::{resample::StreamingMono, Enhancer};
use sonora::{config::EchoCanceller, AudioProcessing, Config, StreamConfig};
use std::time::Instant;

/// 10 ms of far end.
const FAR: usize = RATE as usize / 100;
/// A far end this late (in 10 ms steps) means the speakers paused.
const LATE: i32 = -3;
/// Never let the far end run ahead further than this: the canceller looks back half a second.
const AHEAD: i32 = 12;

/// Takes out what lies below every voice (50 Hz, 24 dB per octave): a bumped desk, a fan, a
/// constant offset. Nobody hears it, but the canceller turns the microphone down while the
/// others talk, and rumble that is turned up and down becomes a thump.
struct Rumble([Highpass; 2]);

struct Highpass {
    b: f64,
    a: [f64; 2],
    past: [f64; 2],
}

impl Rumble {
    fn new(rate: u32) -> Self {
        // The two halves of a fourth-order Butterworth filter.
        Self([0.541_196_1, 1.306_563].map(|q| {
            let w = std::f64::consts::TAU * 50.0 / rate as f64;
            let alpha = w.sin() / (2.0 * q);
            let a0 = 1.0 + alpha;
            Highpass {
                b: (1.0 + w.cos()) / 2.0 / a0,
                a: [-2.0 * w.cos() / a0, (1.0 - alpha) / a0],
                past: [0.0; 2],
            }
        }))
    }

    fn remove(&mut self, samples: &mut [f32]) {
        for sample in samples {
            let mut x = *sample as f64;
            for stage in &mut self.0 {
                let y = stage.b * x + stage.past[0];
                stage.past[0] = -2.0 * stage.b * x - stage.a[0] * y + stage.past[1];
                stage.past[1] = stage.b * x - stage.a[1] * y;
                x = y;
            }
            *sample = x as f32;
        }
    }
}

/// The canceller and its view of the far end.
struct Canceller {
    apm: AudioProcessing,
    rumble: Rumble,
    near: Vec<f32>,
    far: Reader,
    block: Vec<f32>,
    unused: Vec<f32>,
    /// 10 ms steps of far end given minus steps of microphone given.
    ahead: i32,
    filled: usize,
    started: bool,
}

impl Canceller {
    fn new(rate: u32, far: Reader) -> Self {
        let apm = AudioProcessing::builder()
            .config(Config {
                echo_canceller: Some(EchoCanceller {
                    // `Rumble` does it, lower: this one starts within deep voices.
                    enforce_high_pass_filtering: false,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .capture_config(StreamConfig::new(rate, 1))
            .render_config(StreamConfig::new(RATE, 1))
            .build();
        Self {
            apm,
            rumble: Rumble::new(rate),
            near: Vec::new(),
            far,
            block: vec![0.0; FAR],
            unused: vec![0.0; FAR],
            ahead: 0,
            filled: 0,
            started: false,
        }
    }

    /// Forget how the two streams line up (a gap in the microphone).
    fn realign(&mut self) {
        self.started = false;
    }

    /// Add one sample of far end. Complete steps go to the canceller.
    fn add(&mut self, sample: f32) -> Result<()> {
        self.block[self.filled] = sample;
        self.filled += 1;
        if self.filled == FAR {
            self.filled = 0;
            if self.ahead < AHEAD {
                self.give()?;
            }
        }
        Ok(())
    }

    fn give(&mut self) -> Result<()> {
        self.apm
            .process_render_f32(&[&self.block], &mut [&mut self.unused])
            .map_err(|e| eyre!("Echo removal: {e:?}"))?;
        self.ahead += 1;
        Ok(())
    }

    /// Remove the echo from 10 ms of microphone.
    fn process(&mut self, near: &[f32], out: &mut [f32]) -> Result<()> {
        if !self.started {
            // What was played before the microphone opened says nothing about this stream.
            self.started = true;
            self.ahead = 0;
            self.filled = 0;
            self.far.start_at(Instant::now());
        }
        while let Some(sample) = self.far.next() {
            self.add(sample)?;
        }
        if self.ahead <= LATE {
            while self.ahead < 0 {
                self.add(0.0)?;
                self.far.bridged(1);
            }
        }
        self.near.clear();
        self.near.extend_from_slice(near);
        self.rumble.remove(&mut self.near);
        self.apm
            .process_capture_f32(&[&self.near], &mut [out])
            .map_err(|e| eyre!("Echo removal: {e:?}"))?;
        self.ahead -= 1;
        Ok(())
    }
}

/// A voice model that hears the microphone without the echo of the speakers.
pub struct EchoFree {
    inner: Box<dyn Enhancer>,
    canceller: Canceller,
    /// 10 ms at the rate the canceller works at.
    step: usize,
    /// For models at a rate the canceller does not know: to 48 kHz and back.
    convert: Option<(StreamingMono, StreamingMono)>,
    near: Vec<f32>,
    clean: Vec<f32>,
    /// Keeps the far end coming while this lives.
    _far: Subscription,
}

impl EchoFree {
    /// `far` carries what the speakers play.
    pub fn new(inner: Box<dyn Enhancer>, far: (Reader, Subscription)) -> Result<Self> {
        let model = inner.sample_rate();
        let direct = matches!(model, 16_000 | 32_000 | 48_000);
        let rate = if direct { model } else { RATE };
        let convert = if direct {
            None
        } else {
            Some((
                StreamingMono::new(model, rate)?,
                StreamingMono::new(rate, model)?,
            ))
        };
        let step = rate as usize / 100;
        Ok(Self {
            canceller: Canceller::new(rate, far.0),
            step,
            convert,
            near: Vec::with_capacity(step * 8),
            clean: Vec::with_capacity(step * 8),
            inner,
            _far: far.1,
        })
    }

    fn remove_echo(&mut self, input: &[f32]) -> Result<()> {
        match &mut self.convert {
            None => self.near.extend_from_slice(input),
            Some((up, _)) => {
                for &sample in input {
                    up.push(sample, |s| self.near.push(s));
                }
            }
        }
        let mut out = [0f32; FAR];
        let mut done = 0;
        while self.near.len() - done >= self.step {
            let near = &self.near[done..done + self.step];
            self.canceller.process(near, &mut out[..self.step])?;
            done += self.step;
            match &mut self.convert {
                None => self.clean.extend_from_slice(&out[..self.step]),
                Some((_, down)) => {
                    for &sample in &out[..self.step] {
                        down.push(sample, |s| self.clean.push(s));
                    }
                }
            }
        }
        self.near.drain(..done);
        Ok(())
    }
}

impl Enhancer for EchoFree {
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn frame(&self) -> usize {
        self.inner.frame()
    }
    fn latency(&self) -> usize {
        self.inner.latency()
    }
    fn reset(&mut self) {
        self.canceller.realign();
        self.near.clear();
        self.clean.clear();
        self.inner.reset();
    }
    fn prepare(&mut self) -> Result<()> {
        self.inner.prepare()
    }
    fn process_into(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        self.remove_echo(input)?;
        let whole = self.clean.len() - self.clean.len() % self.inner.frame();
        self.inner.process_into(&self.clean[..whole], out)?;
        self.clean.drain(..whole);
        Ok(())
    }
    fn flush(&mut self) -> Result<Vec<f32>> {
        let clean = std::mem::take(&mut self.clean);
        let mut out = Vec::new();
        self.inner.process_into(&clean, &mut out)?;
        out.extend(self.inner.flush()?);
        self.near.clear();
        Ok(out)
    }
    fn worker_scheduling(&self) -> hush_core::WorkerScheduling {
        self.inner.worker_scheduling()
    }
    /// The model alone: the next session brings its own far end.
    fn into_boxed(self: Box<Self>) -> Box<dyn Enhancer> {
        self.inner.into_boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::super::bus::Bus;
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    /// Passes audio through at one rate.
    struct Same(u32);
    impl Enhancer for Same {
        fn sample_rate(&self) -> u32 {
            self.0
        }
        fn frame(&self) -> usize {
            self.0 as usize / 100
        }
        fn latency(&self) -> usize {
            0
        }
        fn reset(&mut self) {}
        fn prepare(&mut self) -> Result<()> {
            Ok(())
        }
        fn process_into(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
            out.extend_from_slice(input);
            Ok(())
        }
        fn flush(&mut self) -> Result<Vec<f32>> {
            Ok(Vec::new())
        }
        fn worker_scheduling(&self) -> hush_core::WorkerScheduling {
            hush_core::WorkerScheduling::OsDefault
        }
        fn into_boxed(self: Box<Self>) -> Box<dyn Enhancer> {
            self
        }
    }

    /// Something like speech: noise that comes and goes in syllables, with a tilt.
    fn speech(seconds: usize, seed: u64) -> Vec<f32> {
        let (mut state, mut low) = (seed | 1, 0f32);
        (0..seconds * RATE as usize)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let noise = (state >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
                low += 0.15 * (noise - low);
                let t = i as f32 / RATE as f32;
                let beat = (t * (3.1 + seed as f32 % 1.7) * std::f32::consts::TAU).sin();
                low * beat.max(0.0) * 0.6
            })
            .collect()
    }

    fn level(samples: &[f32]) -> f32 {
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
        10.0 * power.max(1e-12).log10()
    }

    /// 24 seconds: nothing plays at first, they talk, the speakers pause while I talk, they
    /// talk again.
    fn call(rate: u32, rumble: f32) -> (Vec<f32>, Vec<f32>) {
        let (far, me) = (speech(24, 7), speech(24, 99));
        let paused = |i: usize| matches!(i / RATE as usize, 0..=2 | 10..=15);
        let mut mic: Vec<f32> = (0..far.len())
            .map(|i| if paused(i) { me[i] } else { 0.0 })
            .collect();
        // Two paths from the speaker to the microphone, 41 and 47 ms long.
        for i in (0..far.len()).filter(|&i| !paused(i)) {
            for (delay, gain) in [(1968, 0.5), (2256, -0.2)] {
                if let Some(slot) = mic.get_mut(i + delay) {
                    *slot += far[i] * gain;
                }
            }
        }
        for (i, sample) in mic.iter_mut().enumerate() {
            *sample += rumble * (i as f32 / RATE as f32 * 17.5 * std::f32::consts::TAU).sin();
        }
        let mic = hush_core::resample::mono(&mic, RATE, rate).unwrap();
        let mut echo_free = {
            let bus = Arc::new(Bus::default());
            let model = Box::new(Same(rate));
            (
                EchoFree::new(model, bus.subscribe(1.0).unwrap()).unwrap(),
                bus,
            )
        };
        let (step, start, mut out) = (rate as usize / 100, Instant::now(), Vec::new());
        for block in 0..mic.len() / step {
            // Loopback arrives 10 ms late, and not at all while nothing plays.
            if block > 0 && !paused((block - 1) * FAR) {
                let at = start + Duration::from_millis(10) * (block as u32 - 1);
                echo_free.1.push(
                    RATE,
                    &far[(block - 1) * FAR..block * FAR],
                    at,
                    Duration::from_millis(6),
                );
            }
            let near = &mic[block * step..(block + 1) * step];
            echo_free.0.process_into(near, &mut out).unwrap();
        }
        let back = |x: &[f32]| hush_core::resample::mono(x, rate, RATE).unwrap();
        (back(&mic), back(&out))
    }

    #[test]
    fn removes_what_the_speakers_play_and_keeps_my_voice() {
        for rate in [48_000, 24_000, 16_000] {
            let (mic, out) = call(rate, 0.0);
            let part = |x: &[f32], from: f32, to: f32| {
                level(&x[(from * RATE as f32) as usize..(to * RATE as f32) as usize])
            };
            let removed = part(&mic, 5.0, 9.9) - part(&out, 5.0, 9.9);
            assert!(removed > 25.0, "{rate}: echo down by {removed:.1} dB only");
            let kept = part(&mic, 11.0, 15.5) - part(&out, 11.0, 15.5);
            assert!(kept.abs() < 1.5, "{rate}: my voice changed by {kept:.1} dB");
            // The speakers go on after a pause: still in step.
            let again = part(&mic, 16.5, 23.0) - part(&out, 16.5, 23.0);
            assert!(again > 25.0, "{rate}: after a pause {again:.1} dB only");
        }
    }
    /// Seen with a real input: a strong tone far below hearing, chopped into a thump each time
    /// the other side spoke.
    #[test]
    fn rumble_stays_silent_while_they_talk() {
        for rate in [48_000, 24_000, 16_000] {
            let (_, out) = call(rate, 0.19);
            for (from, to) in [(5, 9), (17, 23)] {
                let heard = level(&out[from * RATE as usize..to * RATE as usize]);
                assert!(heard < -50.0, "{rate}: {heard:.1} dB from {from} s");
            }
        }
    }
}
