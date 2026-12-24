//! Recordings on disk: Opus in Ogg, stereo, your voice left and theirs right. Two speakers in
//! one file of about 15 MB an hour, and the transcript always knows who spoke.
use eyre::{eyre, Result};
use opus_pure::{
    Application, OggOpusReader, OggOpusWriter, OpusEncoder, OpusHead, OpusTags, RateControl, Trim,
    MAX_PACKET_BYTES, MAX_PACKET_SAMPLES,
};
use std::{
    fs::File,
    io::{BufReader, Write},
    path::Path,
};

/// 20 ms steps everywhere.
pub const STEP_MS: usize = 20;
/// Recordings keep everything a voice has.
pub const RATE: u32 = 48_000;
/// Speech recognition needs no more.
pub const SPEECH_RATE: u32 = 16_000;

fn opus(error: impl std::fmt::Display) -> eyre::Report {
    eyre!("Opus: {error}")
}

/// Writes one Opus file, 20 ms at a time.
pub struct VoiceWriter<W: Write> {
    encoder: OpusEncoder,
    writer: OggOpusWriter<W>,
    packet: Vec<u8>,
    step: usize,
}

impl<W: Write> VoiceWriter<W> {
    fn new(sink: W, rate: u32, channels: usize, use_for: Application, bits: i32) -> Result<Self> {
        let mut encoder = OpusEncoder::new(rate as i32, channels, use_for).map_err(opus)?;
        encoder.bitrate_bps = bits;
        encoder.rate_control = RateControl::Vbr;
        // Half the work of the default, for a difference nobody hears in speech.
        encoder.complexity = 5;
        let head = OpusHead::for_encoder(&encoder, rate);
        let mut tags = OpusTags::new();
        tags.push("ENCODER", "Hush AI").map_err(opus)?;
        let mut writer = OggOpusWriter::with_tags(sink, head, tags).map_err(opus)?;
        // About a second each: a crash loses no more than that.
        writer.set_page_target(4000);
        Ok(Self {
            encoder,
            writer,
            packet: vec![0; MAX_PACKET_BYTES],
            step: rate as usize * STEP_MS / 1000,
        })
    }

    /// A recording: you left, they right.
    pub fn recording(sink: W) -> Result<Self> {
        Self::new(sink, RATE, 2, Application::Audio, 40_000)
    }

    /// One voice, for a speech recognizer.
    pub fn speech(sink: W) -> Result<Self> {
        Self::new(sink, SPEECH_RATE, 1, Application::Voip, 24_000)
    }

    /// Add one step (interleaved).
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let size = self
            .encoder
            .encode(samples, self.step, &mut self.packet)
            .map_err(opus)?;
        self.writer.write_packet(&self.packet[..size]).map_err(opus)
    }

    pub fn finish(self) -> Result<W> {
        self.writer.finish().map_err(opus)
    }
}

/// Read a recording in 20 ms steps at `rate` (an Opus rate). A file cut short by a crash reads
/// up to where it ends. `each` gets the step's number, your voice and theirs.
pub fn read(
    path: &Path,
    rate: u32,
    mut each: impl FnMut(usize, &[f32], &[f32]) -> Result<()>,
) -> Result<usize> {
    let file = BufReader::new(File::open(path)?);
    let mut reader = OggOpusReader::new(file).map_err(opus)?;
    let head = reader.head().clone();
    let channels = head.channel_count as usize;
    let mut decoder = head.decoder(rate as i32).map_err(opus)?;
    let mut trim = Trim::new(&head, rate as i32, channels).map_err(opus)?;
    let mut block = vec![0f32; MAX_PACKET_SAMPLES * channels];
    let step = rate as usize * STEP_MS / 1000;
    let (mut left, mut right) = (Vec::with_capacity(step * 8), Vec::with_capacity(step * 8));
    let mut count = 0;
    // An unreadable page ends the recording: what came before it is good.
    while let Ok(Some(packet)) = reader.read_packet() {
        let Ok(samples) = decoder.decode(&packet.data, MAX_PACKET_SAMPLES, &mut block) else {
            break;
        };
        for frame in trim
            .keep(&packet, &block[..samples * channels])
            .chunks_exact(channels)
        {
            left.push(frame[0]);
            right.push(frame[channels - 1]);
            if left.len() == step {
                each(count, &left, &right)?;
                count += 1;
                left.clear();
                right.clear();
            }
        }
    }
    Ok(count)
}

/// How long a recording is, without decoding it.
pub fn duration_ms(path: &Path) -> Result<u64> {
    let mut reader = OggOpusReader::new(BufReader::new(File::open(path)?)).map_err(opus)?;
    let mut packets = 0;
    while let Ok(Some(_)) = reader.read_packet() {
        packets += 1;
    }
    Ok(packets * STEP_MS as u64)
}

/// The same audio in Apple's container: older macOS versions do not play Ogg.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn to_caf(from: &Path, to: &Path) -> Result<()> {
    let mut reader = OggOpusReader::new(BufReader::new(File::open(from)?)).map_err(opus)?;
    let head = reader.head().clone();
    let temporary = to.with_extension("tmp");
    let sink = std::io::BufWriter::new(File::create(&temporary)?);
    let mut writer = opus_pure::CafOpusWriter::new(sink, head).map_err(opus)?;
    while let Ok(Some(packet)) = reader.read_packet() {
        writer.write_packet(&packet.data).map_err(opus)?;
    }
    writer.finish().map_err(opus)?.flush()?;
    std::fs::rename(&temporary, to)?;
    Ok(())
}

/// Whether `source` starts like an Ogg file.
#[cfg(test)]
pub fn is_ogg(mut source: impl std::io::Read) -> bool {
    let mut magic = [0; 4];
    source.read_exact(&mut magic).is_ok() && &magic == b"OggS"
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A buzzing voice: harmonics that swell in syllables.
    pub fn voice(step: usize, rate: u32, pitch: f32) -> Vec<f32> {
        let samples = rate as usize * STEP_MS / 1000;
        (0..samples)
            .map(|i| {
                let t = (step * samples + i) as f32 / rate as f32;
                let turn = t * std::f32::consts::TAU;
                let buzz: f32 = (1..12)
                    .map(|h| (turn * pitch * h as f32).sin() / h as f32)
                    .sum();
                buzz * 0.12 * (0.6 + 0.4 * (turn * 4.0).sin())
            })
            .collect()
    }

    pub fn level(samples: &[f32]) -> f32 {
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
        10.0 * power.max(1e-12).log10()
    }

    /// `turns` says for each second who speaks: 'm'e, 't'hem, 'b'oth, or nobody.
    pub fn write_call(path: &Path, turns: &str) {
        let mut writer = VoiceWriter::recording(File::create(path).unwrap()).unwrap();
        let quiet = vec![0f32; RATE as usize / 50];
        for (second, who) in turns.chars().enumerate() {
            for step in second * 50..(second + 1) * 50 {
                let me = voice(step, RATE, 120.0);
                let them = voice(step, RATE, 210.0);
                let left = if "mb".contains(who) { &me } else { &quiet };
                let right = if "tb".contains(who) { &them } else { &quiet };
                let both: Vec<f32> = left.iter().zip(right).flat_map(|(l, r)| [*l, *r]).collect();
                writer.write(&both).unwrap();
            }
        }
        writer.finish().unwrap();
    }

    #[test]
    fn a_recording_keeps_the_two_voices_apart() {
        let path = std::env::temp_dir().join(format!("hush-voices-{}.ogg", std::process::id()));
        write_call(&path, "mmmttt..bbb");
        assert!(is_ogg(File::open(&path).unwrap()));
        assert_eq!(duration_ms(&path).unwrap(), 11_000);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let steps = read(&path, SPEECH_RATE, |_, l, r| {
            left.push(level(l));
            right.push(level(r));
            Ok(())
        })
        .unwrap();
        // The encoder's delay is trimmed from the start.
        assert!((548..=550).contains(&steps), "{steps}");
        let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
        let (me, them) = (mean(&left[10..140]), mean(&right[160..290]));
        let (their_silence, my_silence) = (mean(&right[10..140]), mean(&left[160..290]));
        println!(
            "voices {me:.0} and {them:.0} dB, silence {their_silence:.0} and {my_silence:.0} dB"
        );
        assert!(me > -30.0 && them > -30.0);
        // The silent side stays far below the one that speaks.
        assert!(their_silence < me - 30.0 && my_silence < them - 30.0);
        // A crash in the middle of a page: everything before it reads.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() * 2 / 3]).unwrap();
        let left_over = read(&path, SPEECH_RATE, |_, _, _| Ok(())).unwrap();
        assert!((150..500).contains(&left_over), "{left_over}");
        let caf = path.with_extension("caf");
        to_caf(&path, &caf).unwrap();
        assert!(std::fs::read(&caf).unwrap().starts_with(b"caff"));
        let _ = std::fs::remove_file(caf);
        let _ = std::fs::remove_file(path);
    }
}
