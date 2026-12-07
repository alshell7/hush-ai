//! "What they heard": the last few seconds of the microphone and of exactly what the Hush AI
//! Microphone received, so a user can listen to the call they just had and see what got through.
//!
//! The callbacks only ever push into [`rtrb`] rings; a collector thread drains them into bounded
//! buffers, so nothing here allocates, locks or waits on the audio path. With the feature off the
//! callbacks receive `None` and copy nothing.
//!
//! Audio is kept in memory only. Files appear when the user asks for a snapshot or saves one.

use hound::{SampleFormat as WavFormat, WavSpec, WavWriter};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

/// How often the collector moves samples out of the rings: often enough that a 2 s ring cannot
/// overflow, cheap enough to be invisible.
const TICK: Duration = Duration::from_millis(200);
/// Ring capacity per signal, in seconds. Only has to cover one collector tick plus jitter.
const RING_SECONDS: usize = 2;
/// One sample per second of `rms_per_second`, expressed in dB below full scale (0 = loud).
const RMS_MIN_DB: f32 = -80.0;

/// One signal's ring producer, handed to a callback and forgotten when the session ends.
pub struct Tap {
    producer: Producer<f32>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl Tap {
    /// Push a block. Drops what does not fit and counts it: a recorder never stalls audio.
    #[inline]
    pub fn push(&mut self, block: &[f32]) {
        use std::sync::atomic::Ordering;
        let mut lost = 0;
        for &sample in block {
            if self.producer.push(sample).is_err() {
                lost += 1;
            }
        }
        if lost > 0 {
            self.dropped.fetch_add(lost as u64, Ordering::Relaxed);
        }
    }
}

/// Producers for one live session. Both are `None` when the feature is off.
pub struct Taps {
    pub mic: Option<Tap>,
    pub sent: Option<Tap>,
}

struct Lane {
    /// Sample rate the ring was written at; the exported WAV uses it.
    rate: u32,
    samples: VecDeque<f32>,
    consumer: Option<Consumer<f32>>,
    peak: f32,
}

impl Lane {
    fn new(rate: u32) -> Self {
        Self {
            rate: rate.max(1),
            samples: VecDeque::new(),
            consumer: None,
            peak: 0.0,
        }
    }

    fn cap(&self, seconds: u32) -> usize {
        self.rate as usize * seconds as usize
    }

    /// Move everything currently in the ring into the buffer, then keep at most `seconds`.
    fn drain(&mut self, seconds: u32) {
        let Some(consumer) = self.consumer.as_mut() else {
            return;
        };
        while let Ok(sample) = consumer.pop() {
            self.peak = self.peak.max(sample.abs());
            self.samples.push_back(sample);
        }
        let cap = self.cap(seconds);
        while self.samples.len() > cap {
            self.samples.pop_front();
        }
    }

    fn rms_per_second(&self) -> Vec<u8> {
        let window = self.rate as usize;
        if window == 0 || self.samples.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.samples.len() / window + 1);
        for chunk in self.samples.iter().collect::<Vec<_>>().chunks(window) {
            let mean = chunk.iter().map(|v| **v * **v).sum::<f32>() / chunk.len() as f32;
            let db = 10.0 * (mean + 1e-12).log10();
            let scaled = ((db - RMS_MIN_DB) / -RMS_MIN_DB).clamp(0.0, 1.0);
            out.push((scaled * 100.0) as u8);
        }
        out
    }

    fn floor_db(&self) -> f32 {
        // 10th percentile of 100 ms RMS: robust to speech, sensitive to a quiet room.
        let window = (self.rate as usize / 10).max(1);
        let mut frames: Vec<f32> = self
            .samples
            .iter()
            .collect::<Vec<_>>()
            .chunks(window)
            .map(|chunk| {
                let mean = chunk.iter().map(|v| **v * **v).sum::<f32>() / chunk.len() as f32;
                10.0 * (mean + 1e-12).log10()
            })
            .collect();
        if frames.is_empty() {
            return -120.0;
        }
        frames.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        frames[(frames.len() / 10).min(frames.len() - 1)]
    }

    fn peak_db(&self) -> f32 {
        20.0 * (self.peak + 1e-12).log10()
    }
}

struct Shared {
    mic: Lane,
    sent: Lane,
    enabled: bool,
    seconds: u32,
    /// Where the temporary WAVs live. Set from the app's cache folder on the first configure.
    cache: Option<PathBuf>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| {
        let dropped = Arc::new(std::sync::atomic::AtomicU64::new(0));
        start_collector();
        Mutex::new(Shared {
            mic: Lane::new(48_000),
            sent: Lane::new(48_000),
            enabled: false,
            seconds: 30,
            cache: None,
            dropped,
        })
    })
}

fn start_collector() {
    thread::Builder::new()
        .name("hush-heard".into())
        .spawn(|| loop {
            thread::sleep(TICK);
            let Ok(mut shared) = shared().lock() else {
                continue;
            };
            if !shared.enabled {
                continue;
            }
            let seconds = shared.seconds;
            shared.mic.drain(seconds);
            shared.sent.drain(seconds);
        })
        .ok();
}

/// Apply the user's choice. Called when settings load and whenever they change.
pub fn configure(cache: Option<PathBuf>, enabled: bool, seconds: u32) {
    let seconds = if matches!(seconds, 10 | 30 | 60) {
        seconds
    } else {
        30
    };
    let Ok(mut shared) = shared().lock() else {
        return;
    };
    if cache.is_some() {
        shared.cache = cache;
    }
    shared.enabled = enabled;
    shared.seconds = seconds;
    if !enabled {
        shared.mic.samples.clear();
        shared.sent.samples.clear();
        let dir = shared.cache.clone();
        drop(shared);
        if let Some(dir) = dir {
            let _ = remove_files(&dir);
        }
        return;
    }
    // A shorter window applies at once rather than on the next tick.
    let cap = shared.mic.cap(seconds);
    while shared.mic.samples.len() > cap {
        shared.mic.samples.pop_front();
    }
    let cap = shared.sent.cap(seconds);
    while shared.sent.samples.len() > cap {
        shared.sent.samples.pop_front();
    }
}

/// Keeps the collector wired for as long as the live session lives; dropping it detaches.
pub struct Session;

impl Drop for Session {
    fn drop(&mut self) {
        detach();
    }
}

/// Wire a new live session. Returns the producers for the callbacks; the collector keeps working
/// across session restarts, so history survives a device or setting change.
pub fn attach(mic_rate: u32, sent_rate: u32, enabled: bool, seconds: u32) -> (Taps, Session) {
    let mut shared = shared().lock().expect("heard collector");
    shared.mic.rate = mic_rate.max(1);
    shared.sent.rate = sent_rate.max(1);
    shared.enabled = enabled;
    shared.seconds = if matches!(seconds, 10 | 30 | 60) {
        seconds
    } else {
        30
    };
    let dropped = shared.dropped.clone();
    if !shared.enabled {
        return (
            Taps {
                mic: None,
                sent: None,
            },
            Session,
        );
    }
    let (mic_tx, mic_rx) = RingBuffer::<f32>::new(RING_SECONDS * shared.mic.rate as usize);
    let (sent_tx, sent_rx) = RingBuffer::<f32>::new(RING_SECONDS * shared.sent.rate as usize);
    shared.mic.consumer = Some(mic_rx);
    shared.sent.consumer = Some(sent_rx);
    (
        Taps {
            mic: Some(Tap {
                producer: mic_tx,
                dropped: dropped.clone(),
            }),
            sent: Some(Tap {
                producer: sent_tx,
                dropped,
            }),
        },
        Session,
    )
}

/// A session ended: stop draining the old rings, keep what was collected.
pub fn detach() {
    let Ok(mut shared) = shared().lock() else {
        return;
    };
    shared.mic.consumer = None;
    shared.sent.consumer = None;
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub enabled: bool,
    pub seconds: u32,
    pub has_data: bool,
}

pub fn info() -> Info {
    let Ok(shared) = shared().lock() else {
        return Info {
            enabled: false,
            seconds: 30,
            has_data: false,
        };
    };
    Info {
        enabled: shared.enabled,
        seconds: shared.seconds,
        has_data: !shared.mic.samples.is_empty() || !shared.sent.samples.is_empty(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub mic_peak_db: f32,
    pub sent_peak_db: f32,
    pub mic_floor_db: f32,
    pub sent_floor_db: f32,
    pub rms_per_second: Vec<u8>,
    pub dropped: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub seconds: f32,
    pub mic_rate: u32,
    pub sent_rate: u32,
    pub mic_path: String,
    pub sent_path: String,
    pub stats: Stats,
}

/// Write the last N seconds to two WAV files in the app cache and describe them.
pub fn snapshot(cache: &Path) -> eyre::Result<Snapshot> {
    let (mic, sent, stats, mic_rate, sent_rate) = {
        let mut shared = shared().lock().map_err(|_| eyre::eyre!("recorder busy"))?;
        let seconds = shared.seconds;
        shared.mic.drain(seconds);
        shared.sent.drain(seconds);
        let stats = Stats {
            mic_peak_db: shared.mic.peak_db(),
            sent_peak_db: shared.sent.peak_db(),
            mic_floor_db: shared.mic.floor_db(),
            sent_floor_db: shared.sent.floor_db(),
            rms_per_second: shared.sent.rms_per_second(),
            dropped: shared.dropped.load(std::sync::atomic::Ordering::Relaxed),
        };
        (
            shared.mic.samples.iter().copied().collect::<Vec<f32>>(),
            shared.sent.samples.iter().copied().collect::<Vec<f32>>(),
            stats,
            shared.mic.rate,
            shared.sent.rate,
        )
    };
    let dir = cache.join("heard");
    fs::create_dir_all(&dir)?;
    let mic_path = dir.join("mic.wav");
    let sent_path = dir.join("sent.wav");
    write_wav(&mic_path, &mic, mic_rate)?;
    write_wav(&sent_path, &sent, sent_rate)?;
    Ok(Snapshot {
        seconds: sent.len() as f32 / sent_rate.max(1) as f32,
        mic_rate,
        sent_rate,
        mic_path: mic_path.to_string_lossy().into_owned(),
        sent_path: sent_path.to_string_lossy().into_owned(),
        stats,
    })
}

fn write_wav(path: &Path, samples: &[f32], rate: u32) -> eyre::Result<()> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: rate.max(1),
        bits_per_sample: 16,
        sample_format: WavFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec)?;
    for &sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * 32_767.0) as i16)?;
    }
    writer.finalize()?;
    Ok(())
}

/// Copy the newest snapshot to where the user asked, adding an extension when they left it off.
pub fn save(cache: &Path, target: &Path, which: &str) -> eyre::Result<PathBuf> {
    let dir = cache.join("heard");
    let source = dir.join(if which == "mic" {
        "mic.wav"
    } else {
        "sent.wav"
    });
    if !source.is_file() {
        eyre::bail!("Take a snapshot first");
    }
    let target = if target.extension().is_some() {
        target.to_path_buf()
    } else {
        target.with_extension("wav")
    };
    fs::copy(&source, &target)
        .map_err(|e| eyre::eyre!("Could not save {}: {e}", target.display()))?;
    Ok(target)
}

/// Forget everything kept so far, and remove the temporary files.
pub fn clear() {
    let dir = match shared().lock() {
        Ok(mut shared) => {
            shared.mic.samples.clear();
            shared.sent.samples.clear();
            shared.mic.peak = 0.0;
            shared.sent.peak = 0.0;
            shared
                .dropped
                .store(0, std::sync::atomic::Ordering::Relaxed);
            shared.cache.clone()
        }
        Err(_) => None,
    };
    if let Some(dir) = dir {
        let _ = remove_files(&dir);
    }
}

fn remove_files(cache: &Path) -> std::io::Result<()> {
    let dir = cache.join("heard");
    for name in ["mic.wav", "sent.wav"] {
        let path = dir.join(name);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}
