//! Audio handed from where it is played or processed to whoever needs it at the moment: the
//! echo canceller and the meeting recorder.
//!
//! Three buses: your voice after noise cancellation, their voice before translation, and
//! everything the speakers play. Without subscribers a bus costs one check per block.
//!
//! Devices that play nothing deliver nothing, so a [`Writer`] notes where in time the sound goes
//! on after a pause, and a [`Reader`] turns that back into silence: every stream keeps real time.
use eyre::{eyre, Result};
use hush_core::resample::StreamingMono;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

/// Readers get mono at this rate.
pub const RATE: u32 = 48_000;
/// In the queue: the next two values say where in time the next sample belongs. Sent first, and
/// after every pause.
const PLACE: f32 = f32::INFINITY;
/// An `f32` counts exactly up to 2^24, so a position travels in two halves.
const HALF: u64 = 1 << 20;

/// A moment as a sample position, the same for every bus.
pub fn position(at: Instant) -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    // A little in the past: sound is reported after it was heard.
    let epoch = EPOCH.get_or_init(|| {
        let now = Instant::now();
        now.checked_sub(Duration::from_secs(10)).unwrap_or(now)
    });
    (at.saturating_duration_since(*epoch).as_secs_f64() * f64::from(RATE)) as u64
}

/// The writing side of one reader. Use from one audio callback or thread at a time.
struct Writer {
    out: Producer<f32>,
    resample: StreamingMono,
    rate: u32,
    /// When the next sample is due; `None` when the reader must be told where it belongs.
    next: Option<Instant>,
}

impl Writer {
    /// Add samples whose first one was heard at `at`. Times that are off by less than `jitter`
    /// are normal; more is a pause.
    fn push(&mut self, rate: u32, samples: &[f32], at: Instant, jitter: Duration) {
        if rate != self.rate {
            // Another device. The filter's state is worthless across it.
            let Ok(resample) = StreamingMono::new(rate, RATE) else {
                return;
            };
            self.resample = resample;
            self.rate = rate;
        }
        let in_step = self
            .next
            .is_some_and(|next| at.saturating_duration_since(next) <= jitter);
        if !in_step {
            // All three values or none.
            let Ok(mut place) = self.out.write_chunk(3) else {
                self.next = None;
                return;
            };
            let position = position(at);
            let (values, rest) = place.as_mut_slices();
            for (slot, value) in values.iter_mut().chain(rest).zip([
                PLACE,
                (position / HALF) as f32,
                (position % HALF) as f32,
            ]) {
                *slot = value;
            }
            place.commit_all();
        }
        let mut lost = false;
        for &sample in samples {
            let out = &mut self.out;
            self.resample.push(sample, |s| {
                lost |= out.push(if s.is_finite() { s } else { 0.0 }).is_err();
            });
        }
        // A slow reader lost samples: tell it where the next ones belong.
        self.next =
            (!lost).then(|| at + Duration::from_secs_f64(samples.len() as f64 / f64::from(rate)));
    }
}

/// The reading side: one continuous stream in real time.
pub struct Reader {
    queue: Consumer<f32>,
    /// Where in time the next sample belongs that [`next`](Self::next) returns.
    position: u64,
    /// Silence still to give, for a pause.
    silence: u64,
    /// Samples to drop: the caller already went on without them.
    late: u64,
}

impl Reader {
    /// The next sample, if it arrived.
    pub fn next(&mut self) -> Option<f32> {
        loop {
            if self.silence > 0 {
                self.silence -= 1;
                self.position += 1;
                return Some(0.0);
            }
            let sample = self.queue.pop().ok()?;
            if sample == PLACE {
                // The three values arrive together.
                let mut half = || self.queue.pop().unwrap_or(0.0) as u64;
                let place = half() * HALF + half();
                self.silence = place.saturating_sub(self.position);
                self.late = self.position.saturating_sub(place);
            } else if self.late > 0 {
                self.late -= 1;
            } else {
                self.position += 1;
                return Some(sample);
            }
        }
    }

    /// The caller went on with this much silence of its own, because nothing arrived.
    pub fn bridged(&mut self, samples: usize) {
        self.position += samples as u64;
    }

    #[cfg(test)]
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Drop what waits, and go on from this moment.
    pub fn start_at(&mut self, at: Instant) {
        if let Ok(waiting) = self.queue.read_chunk(self.queue.slots()) {
            waiting.commit_all();
        }
        self.position = position(at);
        self.silence = 0;
        self.late = 0;
    }
}

#[derive(Default)]
pub struct Bus {
    writers: Mutex<Vec<(u64, Writer)>>,
}

/// Ends the subscription when dropped.
pub struct Subscription {
    bus: Arc<Bus>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut writers = self.bus.writers.lock().unwrap_or_else(|e| e.into_inner());
        writers.retain(|(id, _)| *id != self.id);
    }
}

impl Bus {
    /// Read this bus from now on. The queue holds `seconds`; a slower reader loses the newest.
    pub fn subscribe(self: &Arc<Self>, seconds: f32) -> Result<(Reader, Subscription)> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        let (out, queue) = RingBuffer::new((seconds * RATE as f32) as usize);
        let writer = Writer {
            out,
            resample: StreamingMono::new(RATE, RATE)?,
            rate: RATE,
            next: None,
        };
        self.writers
            .lock()
            .map_err(|_| eyre!("The audio bus stopped"))?
            .push((id, writer));
        let reader = Reader {
            queue,
            position: position(Instant::now()),
            silence: 0,
            late: 0,
        };
        let bus = self.clone();
        Ok((reader, Subscription { bus, id }))
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub fn is_used(&self) -> bool {
        self.writers.lock().is_ok_and(|w| !w.is_empty())
    }

    /// Give a block to every reader. Never waits: while someone subscribes, a block is missed.
    pub fn push(&self, rate: u32, samples: &[f32], at: Instant, jitter: Duration) {
        if let Ok(mut writers) = self.writers.try_lock() {
            for (_, writer) in writers.iter_mut() {
                writer.push(rate, samples, at, jitter);
            }
        }
    }
}

/// The app's buses.
#[derive(Default)]
pub struct Buses {
    /// Your voice as your calls get it, before translation.
    pub me: Arc<Bus>,
    /// Their voice, cleaned if you like, before translation and volume (Hush AI Speaker only).
    pub them: Arc<Bus>,
    /// Everything the speakers play.
    pub speakers: Arc<Bus>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(10);

    /// A counting signal in 10 ms blocks, to see which sample arrives when.
    fn block(index: usize) -> Vec<f32> {
        (0..480).map(|i| (index * 480 + i) as f32 + 1.0).collect()
    }

    #[test]
    fn a_pause_keeps_its_length_whether_or_not_the_reader_waited() {
        let start = Instant::now();
        for bridged in [0usize, 4800, 24_000] {
            let bus = Arc::new(Bus::default());
            assert!(!bus.is_used());
            let (mut reader, subscription) = bus.subscribe(1.0).unwrap();
            assert!(bus.is_used());
            reader.start_at(start);
            bus.push(RATE, &block(0), start, TICK);
            let mut heard: Vec<f32> = std::iter::from_fn(|| reader.next()).collect();
            // The reader goes on with silence of its own while nothing arrives.
            heard.extend(std::iter::repeat_n(0.0, bridged));
            reader.bridged(bridged);
            // 200 ms without sound, then the block that belongs at 210 ms.
            bus.push(RATE, &block(21), start + TICK * 21, TICK);
            bus.push(RATE, &block(22), start + TICK * 22, TICK);
            heard.extend(std::iter::from_fn(|| reader.next()));
            let position = heard.iter().position(|&s| s == (22 * 480 + 1) as f32);
            if bridged <= 9600 {
                // Rounding a moment to samples may cost one.
                assert!(
                    position.unwrap().abs_diff(22 * 480) <= 1,
                    "bridged {bridged}"
                );
                assert!(heard.len().abs_diff(23 * 480) <= 1);
            } else {
                // Too much silence was given: real sound is dropped until it is in step.
                assert_eq!(position, None);
                assert_eq!(heard.len(), 480 + bridged);
            }
            drop(subscription);
            assert!(!bus.is_used());
        }
    }

    #[test]
    fn a_silent_start_costs_no_sound() {
        // The speakers play their first sound 30 seconds after the call began.
        let start = Instant::now();
        let bus = Arc::new(Bus::default());
        let (mut reader, _keep) = bus.subscribe(1.0).unwrap();
        reader.start_at(start);
        assert_eq!(reader.next(), None);
        reader.bridged(30 * RATE as usize - 960);
        bus.push(RATE, &block(0), start + Duration::from_secs(30), TICK);
        let heard: Vec<f32> = std::iter::from_fn(|| reader.next()).collect();
        assert!(heard.len().abs_diff(960 + 480) <= 1);
        assert_eq!(heard.last(), Some(&480.0));
    }

    #[test]
    fn a_reader_that_fell_behind_gets_back_in_step() {
        let start = Instant::now();
        let bus = Arc::new(Bus::default());
        let (mut reader, _keep) = bus.subscribe(0.1).unwrap();
        reader.start_at(start);
        for i in 0..50usize {
            bus.push(RATE, &block(i), start + TICK * i as u32, TICK);
        }
        while reader.next().is_some() {}
        bus.push(RATE, &block(50), start + TICK * 50, TICK);
        let heard: Vec<f32> = std::iter::from_fn(|| reader.next()).collect();
        assert_eq!(heard.last(), Some(&(51.0 * 480.0)));
        let end = position(start) + 51 * 480;
        assert!(reader.position().abs_diff(end) <= 1);
    }

    #[test]
    fn normal_jitter_is_not_a_pause() {
        let start = Instant::now();
        let bus = Arc::new(Bus::default());
        let (mut reader, _keep) = bus.subscribe(1.0).unwrap();
        reader.start_at(start);
        for i in 0..20usize {
            let jitter = Duration::from_micros((i as u64 * 1931) % 5000);
            bus.push(RATE, &block(i), start + TICK * i as u32 + jitter, TICK);
        }
        let heard: Vec<f32> = std::iter::from_fn(|| reader.next()).collect();
        assert!(heard.len().abs_diff(20 * 480) <= 1);
        assert_eq!(heard.last(), Some(&(20.0 * 480.0)));
    }
}
