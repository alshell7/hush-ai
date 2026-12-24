//! Captures what the speakers play, while someone needs it (Windows and Linux). macOS has no
//! loopback without another permission: there the listener tells what it plays, which is all that
//! calls through Hush AI Speaker play.
use super::bus::{Bus, Buses};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream};
use eyre::{eyre, Result};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

/// How often to look for another output device.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Runs for the whole app.
pub fn run(app: AppHandle) {
    let bus = app.state::<Buses>().speakers.clone();
    let mut open: Option<(Option<String>, cpal::Stream, Arc<AtomicBool>)> = None;
    let mut looked: Option<Instant> = None;
    loop {
        if !bus.is_used() {
            open = None;
            looked = None;
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        if looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
            looked = Some(Instant::now());
            let device = crate::listen::speakers(&app);
            let fits = open.as_ref().is_some_and(|(name, _, failed)| {
                *name == device && !failed.load(Ordering::Relaxed)
            });
            if !fits {
                drop(open.take());
                let failed = Arc::new(AtomicBool::new(false));
                match listen(device.as_deref(), bus.clone(), failed.clone()) {
                    Ok(stream) => open = Some((device, stream, failed)),
                    Err(error) => log::warn!("Cannot hear what the speakers play: {error:#}"),
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Loopback times come from the audio clock; anything beyond this is a pause.
const JITTER: Duration = Duration::from_millis(6);

fn listen(name: Option<&str>, bus: Arc<Bus>, failed: Arc<AtomicBool>) -> Result<Stream> {
    let device = crate::listen::loopback_device(name)?;
    let config = if cfg!(target_os = "windows") {
        device.default_output_config()?
    } else {
        device.default_input_config()?
    };
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    macro_rules! build {
        ($t:ty) => {
            stream::<$t>(&device, &config, bus, failed)?
        };
    }
    let stream = match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I32 => build!(i32),
        SampleFormat::U16 => build!(u16),
        SampleFormat::F64 => build!(f64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::I8 => build!(i8),
        other => return Err(eyre!("Unsupported audio format {other:?}")),
    };
    stream.play()?;
    Ok(stream)
}

fn stream<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    bus: Arc<Bus>,
    failed: Arc<AtomicBool>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate.0;
    let mut mono = [0f32; 1024];
    Ok(device.build_input_stream(
        config,
        move |data: &[T], info| {
            let times = info.timestamp();
            let late = times
                .callback
                .duration_since(&times.capture)
                .filter(|late| *late < Duration::from_millis(500))
                .unwrap_or_default();
            let mut at = Instant::now() - late;
            for block in data.chunks(channels * mono.len()) {
                let mut count = 0;
                for frame in block.chunks_exact(channels) {
                    mono[count] =
                        frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32;
                    count += 1;
                }
                bus.push(rate, &mono[..count], at, JITTER);
                at += Duration::from_secs_f64(count as f64 / f64::from(rate));
            }
        },
        move |error| {
            log::warn!("Speaker loopback: {error}");
            failed.store(true, Ordering::Relaxed);
        },
        None,
    )?)
}
