//! Turns a recording into a transcript with Google or OpenAI, using the user's own key.
//!
//! Only speech is sent: Hush cuts out the pauses, so a call costs less than its length. Your
//! voice and theirs are separate in the file, so who said what needs no guessing.
use crate::conversation::Side;
use crate::voice_file::{self, VoiceWriter, SPEECH_RATE, STEP_MS};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use eyre::{eyre, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Duration,
};

/// Who transcribes and writes the insights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Service {
    Google,
    OpenAi,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::OpenAi => "OpenAI",
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Self::Google => "gemini-transcribe-1",
            Self::OpenAi => "gpt-transcribe",
        }
    }
}

/// One stretch of speech.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// Milliseconds from the start of the recording.
    pub from: u64,
    pub to: u64,
    pub side: Side,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    pub service: Service,
    pub model: String,
    /// Unix time in milliseconds.
    pub at: i64,
    pub languages: Vec<String>,
    pub lines: Vec<Line>,
}

// ---------------------------------------------------------------- Finding speech

/// Steps of 20 ms, `from` to `to`.
type Span = (usize, usize);

/// Speech longer than a cough, with this much around it.
const SHORTEST: usize = 160 / STEP_MS;
const AROUND: usize = 200 / STEP_MS;
/// Pauses inside a sentence.
const BREATH: usize = 400 / STEP_MS;

/// Where one side speaks, from the level of each step in dB. A side that only hears an echo of
/// the other one is not speaking.
fn speech(levels: &[f32], other: &[f32]) -> Vec<Span> {
    let mut sorted: Vec<f32> = levels.iter().copied().filter(|l| *l > -90.0).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let threshold = (floor + 10.0).clamp(-55.0, -38.0);
    let mut spans: Vec<Span> = Vec::new();
    for (i, level) in levels.iter().enumerate() {
        let echo = other.get(i).is_some_and(|other| other - level > 25.0);
        if *level < threshold || echo {
            continue;
        }
        match spans.last_mut() {
            Some((_, to)) if i - *to <= BREATH => *to = i + 1,
            _ => spans.push((i, i + 1)),
        }
    }
    spans.retain(|(from, to)| to - from >= SHORTEST);
    let mut padded: Vec<Span> = Vec::new();
    for (from, to) in spans {
        let (from, to) = (from.saturating_sub(AROUND), (to + AROUND).min(levels.len()));
        match padded.last_mut() {
            Some((_, end)) if from <= *end => *end = to,
            _ => padded.push((from, to)),
        }
    }
    padded
}

/// Join what one person says until the other one speaks or a long pause comes.
fn turns(spans: &[Span], other: &[Span], longest: usize) -> Vec<Span> {
    let pause = 2500 / STEP_MS;
    let mut turns: Vec<Span> = Vec::new();
    for &(from, to) in spans {
        if let Some((start, end)) = turns.last_mut() {
            let answered = other.iter().any(|(f, t)| *f < from && *t > *end);
            if !answered && from.saturating_sub(*end) <= pause && to - *start <= longest {
                *end = to;
                continue;
            }
        }
        turns.push((from, to));
    }
    turns
}

/// Audio to send: pieces of one side's track, joined.
struct Clip {
    side: Side,
    parts: Vec<Span>,
}

/// Silence between two parts, so words do not run together.
const JOINT: usize = 400 / STEP_MS;

impl Clip {
    /// The moment in the recording (ms) for a moment in the clip, and the part it is in.
    fn place(&self, ms: u64) -> (usize, u64) {
        let step = STEP_MS as u64;
        let mut start = 0;
        for (index, (from, to)) in self.parts.iter().enumerate() {
            let length = (to - from) as u64 * step;
            let last = index + 1 == self.parts.len();
            // The silence after a part belongs half to it and half to the next one.
            if last || ms < start + length + JOINT as u64 * step / 2 {
                let inside = ms.saturating_sub(start).min(length);
                return (index, *from as u64 * step + inside);
            }
            start += length + JOINT as u64 * step;
        }
        (0, 0)
    }
}

/// Fill clips of at most `longest` steps with every span, in order.
fn pack(side: Side, spans: &[Span], longest: usize) -> Vec<Clip> {
    let mut clips: Vec<Clip> = Vec::new();
    let mut length = 0;
    for &(mut from, to) in spans {
        while from < to {
            let part = (from, to.min(from + longest));
            let needed = part.1 - part.0 + JOINT;
            match clips.last_mut() {
                Some(clip) if length + needed <= longest => clip.parts.push(part),
                _ => {
                    clips.push(Clip {
                        side,
                        parts: vec![part],
                    });
                    length = 0;
                }
            }
            length += needed;
            from = part.1;
        }
    }
    clips
}

/// Encode every clip in one pass over the recording.
fn encode(path: &Path, clips: &[Clip]) -> Result<Vec<Vec<u8>>> {
    enum State {
        Waiting,
        Open(Box<VoiceWriter<Vec<u8>>>, usize),
        Done(Vec<u8>),
    }
    let silence = vec![0f32; SPEECH_RATE as usize * STEP_MS / 1000];
    let mut states: Vec<State> = clips.iter().map(|_| State::Waiting).collect();
    let close = |writer: Box<VoiceWriter<Vec<u8>>>| -> Result<State> {
        let mut writer = writer;
        // The encoder holds the last few milliseconds back.
        writer.write(&silence)?;
        Ok(State::Done(writer.finish()?))
    };
    voice_file::read(path, SPEECH_RATE, |step, me, them| {
        for (clip, state) in clips.iter().zip(&mut states) {
            if matches!(state, State::Waiting) && step == clip.parts[0].0 {
                *state = State::Open(Box::new(VoiceWriter::speech(Vec::new())?), 0);
            }
            let State::Open(writer, part) = state else {
                continue;
            };
            let (from, to) = clip.parts[*part];
            if step < from {
                continue;
            }
            writer.write(if clip.side == Side::Me { me } else { them })?;
            if step + 1 < to {
                continue;
            }
            *part += 1;
            if *part < clip.parts.len() {
                for _ in 0..JOINT {
                    writer.write(&silence)?;
                }
            } else if let State::Open(writer, _) = std::mem::replace(state, State::Waiting) {
                *state = close(writer)?;
            }
        }
        Ok(())
    })?;
    states
        .into_iter()
        .map(|state| match state {
            State::Done(bytes) => Ok(bytes),
            State::Open(writer, _) => match close(writer)? {
                State::Done(bytes) => Ok(bytes),
                _ => unreachable!("closed"),
            },
            State::Waiting => Err(eyre!("The recording is shorter than expected.")),
        })
        .collect()
}

// ---------------------------------------------------------------- Transcribing

/// Google takes up to 20 MB in one request; this is far below, and a failed part repeats quickly.
const GOOGLE_CLIP: usize = 20 * 60_000 / STEP_MS;
const OPENAI_CLIP: usize = 5 * 60_000 / STEP_MS;

/// Transcribe a recording. `progress` gets 0 to 1.
pub fn run(
    path: &Path,
    service: Service,
    key: &str,
    progress: impl Fn(f32) + Sync,
) -> Result<Transcript> {
    let (mut mine, mut theirs) = (Vec::new(), Vec::new());
    let level = |x: &[f32]| {
        10.0 * (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32)
            .max(1e-10)
            .log10()
    };
    voice_file::read(path, SPEECH_RATE, |_, me, them| {
        mine.push(level(me));
        theirs.push(level(them));
        Ok(())
    })?;
    let (me, them) = (speech(&mine, &theirs), speech(&theirs, &mine));
    if me.is_empty() && them.is_empty() {
        return Err(eyre!("Nobody speaks in this recording."));
    }
    let clips: Vec<Clip> = match service {
        Service::Google => pack(Side::Me, &me, GOOGLE_CLIP)
            .into_iter()
            .chain(pack(Side::Them, &them, GOOGLE_CLIP))
            .collect(),
        // OpenAI's model gives no times: one request for each turn keeps the order.
        Service::OpenAi => {
            let one = |side, span| Clip {
                side,
                parts: vec![span],
            };
            let mine = turns(&me, &them, OPENAI_CLIP);
            let theirs = turns(&them, &me, OPENAI_CLIP);
            let split = |spans: Vec<Span>| {
                spans.into_iter().flat_map(|(from, to)| {
                    (from..to)
                        .step_by(OPENAI_CLIP)
                        .map(move |start| (start, to.min(start + OPENAI_CLIP)))
                })
            };
            split(mine)
                .map(|span| one(Side::Me, span))
                .chain(split(theirs).map(|span| one(Side::Them, span)))
                .collect()
        }
    };
    let audio = encode(path, &clips)?;
    progress(0.1);

    // A few requests at a time: quick, and far from every rate limit.
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..clips.len().min(4) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let (Some(clip), Some(audio)) = (clips.get(index), audio.get(index)) else {
                    return;
                };
                let result = match service {
                    Service::Google => google(key, clip, audio),
                    Service::OpenAi => openai(key, clip, audio),
                };
                if result.is_err() {
                    // The others would fail too.
                    next.store(clips.len(), Ordering::Relaxed);
                }
                if let Ok(mut results) = results.lock() {
                    results.push(result);
                }
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                progress(0.1 + 0.9 * done as f32 / clips.len() as f32);
            });
        }
    });
    let (mut lines, mut languages) = (Vec::new(), Vec::new());
    for result in results
        .into_inner()
        .map_err(|_| eyre!("Transcribing stopped"))?
    {
        let (more, spoken) = result?;
        lines.extend(more);
        for language in spoken {
            if !languages.contains(&language) {
                languages.push(language);
            }
        }
    }
    let lines = tidy(lines);
    if lines.is_empty() {
        return Err(eyre!("{} understood no words.", service.name()));
    }
    Ok(Transcript {
        service,
        model: service.model().into(),
        at: chrono::Utc::now().timestamp_millis(),
        languages,
        lines,
    })
}

/// In order, with what one person says in one go on one line.
fn tidy(mut lines: Vec<Line>) -> Vec<Line> {
    lines.retain(|line| line.text.chars().any(char::is_alphanumeric));
    lines.sort_by_key(|line| (line.from, line.to));
    let mut tidy: Vec<Line> = Vec::new();
    for line in lines {
        match tidy.last_mut() {
            Some(last)
                if last.side == line.side
                    && line.from.saturating_sub(last.to) < 1500
                    && line.to.saturating_sub(last.from) < 60_000 =>
            {
                last.text.push(' ');
                last.text.push_str(&line.text);
                last.to = last.to.max(line.to);
            }
            _ => tidy.push(line),
        }
    }
    tidy
}

type Heard = (Vec<Line>, Vec<String>);

const GOOGLE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const OPENAI: &str = "https://api.openai.com/v1";

fn google(key: &str, clip: &Clip, audio: &[u8]) -> Result<Heard> {
    let body = json!({
        "contents": [{ "parts": [{ "inlineData": {
            "mimeType": "audio/ogg",
            "data": BASE64.encode(audio),
        } }] }],
        "generationConfig": { "audioTranscriptionConfig": {
            "mode": "VERBATIM",
            "wordTimestamp": true,
        } },
    });
    let model = Service::Google.model();
    let answer = google_ask(key, model, &body)?;
    Ok(google_lines(clip, &answer))
}

/// Ask a Gemini model.
pub fn google_ask(key: &str, model: &str, body: &Value) -> Result<Value> {
    let body = body.to_string();
    ask(Service::Google, || {
        ureq::post(format!("{GOOGLE}/{model}:generateContent"))
            .header("x-goog-api-key", key)
            .header("Content-Type", "application/json")
            .config()
            .timeout_global(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .build()
            .send(body.as_bytes())
    })
}

/// "12.340s" in milliseconds.
fn offset(value: &Value) -> Option<u64> {
    let seconds: f64 = value.as_str()?.trim_end_matches('s').parse().ok()?;
    Some((seconds * 1000.0) as u64)
}

fn google_lines(clip: &Clip, answer: &Value) -> Heard {
    let (mut lines, mut languages) = (Vec::new(), Vec::new());
    let parts = answer["candidates"][0]["content"]["parts"].as_array();
    for part in parts.into_iter().flatten() {
        let heard = &part["audioTranscription"];
        let text = heard["text"].as_str().unwrap_or_default();
        if let Some(language) = heard["languageCode"].as_str() {
            languages.push(language.to_string());
        }
        // (part, from, to, where the word starts in the text)
        let mut words: Vec<(usize, u64, u64, usize)> = Vec::new();
        let mut cursor = 0;
        for word in heard["words"].as_array().into_iter().flatten() {
            let (Some(name), Some(from)) = (word["word"].as_str(), offset(&word["startOffset"]))
            else {
                continue;
            };
            let to = offset(&word["endOffset"]).unwrap_or(from);
            // The text has the punctuation, and no spaces where the language has none.
            let name = name.trim();
            let at = text[cursor..].find(name).map_or(cursor, |i| cursor + i);
            if text[at..].starts_with(name) {
                cursor = at + name.len();
            }
            let (index, start) = clip.place(from);
            // Google stretches the last word before a pause over the pause.
            let end = match clip.place(to) {
                (same, end) if same == index => end.max(start),
                _ => (clip.parts[index].1 * STEP_MS) as u64,
            };
            words.push((index, start, end, at));
        }
        if words.is_empty() {
            let (first, last) = (clip.parts[0], clip.parts[clip.parts.len() - 1]);
            lines.push(Line {
                from: (first.0 * STEP_MS) as u64,
                to: (last.1 * STEP_MS) as u64,
                side: clip.side,
                text: text.trim().to_string(),
            });
            continue;
        }
        let mut begin = 0;
        for index in 1..=words.len() {
            let split = index == words.len()
                || words[index].0 != words[index - 1].0
                || words[index].1.saturating_sub(words[index - 1].2) > 1200;
            if !split {
                continue;
            }
            let start = if begin == 0 { 0 } else { words[begin].3 };
            let end = words.get(index).map_or(text.len(), |word| word.3);
            lines.push(Line {
                from: words[begin].1,
                to: words[index - 1].2,
                side: clip.side,
                text: text[start..end].trim().to_string(),
            });
            begin = index;
        }
    }
    (lines, languages)
}

fn openai(key: &str, clip: &Clip, audio: &[u8]) -> Result<Heard> {
    let boundary = "hush-ai-7f3a9c41d2e84b06";
    let mut body = Vec::with_capacity(audio.len() + 600);
    for (name, value) in [
        ("model", Service::OpenAi.model()),
        ("response_format", "json"),
    ] {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.ogg\"\r\nContent-Type: audio/ogg\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let answer = ask(Service::OpenAi, || {
        ureq::post(format!("{OPENAI}/audio/transcriptions"))
            .header("Authorization", format!("Bearer {key}"))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .config()
            .timeout_global(Some(Duration::from_secs(300)))
            .http_status_as_error(false)
            .build()
            .send(&body[..])
    })?;
    let languages = answer["languages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["code"].as_str().map(str::to_string))
        .collect();
    let (from, to) = clip.parts[0];
    let line = Line {
        from: (from * STEP_MS) as u64,
        to: (to * STEP_MS) as u64,
        side: clip.side,
        text: answer["text"].as_str().unwrap_or_default().trim().into(),
    };
    Ok((vec![line], languages))
}

/// Ask an OpenAI model.
pub fn openai_ask(key: &str, body: &Value) -> Result<Value> {
    let body = body.to_string();
    ask(Service::OpenAi, || {
        ureq::post(format!("{OPENAI}/responses"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .config()
            .timeout_global(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .build()
            .send(body.as_bytes())
    })
}

/// Whether OpenAI accepts a key, with a request that costs nothing.
pub fn check_openai(key: &str) -> Result<()> {
    let model = Service::OpenAi.model();
    ask(Service::OpenAi, || {
        ureq::get(format!("{OPENAI}/models/{model}"))
            .header("Authorization", format!("Bearer {key}"))
            .config()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .call()
    })
    .map(|_| ())
}

type Sent = std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>;

/// Send a request, again after a pause when the service is busy or the network drops.
fn ask(service: Service, send: impl Fn() -> Sent) -> Result<Value> {
    let name = service.name();
    let mut waits = [2u64, 6, 15].into_iter();
    loop {
        let error = match send() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                let text = response
                    .body_mut()
                    .with_config()
                    .limit(64 << 20)
                    .read_to_string()
                    .unwrap_or_default();
                let answer: Value = serde_json::from_str(&text).unwrap_or_default();
                if status < 300 {
                    return Ok(answer);
                }
                let (message, again) = explain(service, status, &answer);
                if !again {
                    return Err(eyre!(message));
                }
                message
            }
            Err(error) => {
                log::warn!("{name}: {error}");
                format!("Could not reach {name}. Check the internet connection and try again.")
            }
        };
        match waits.next() {
            Some(seconds) => thread::sleep(Duration::from_secs(seconds)),
            None => return Err(eyre!(error)),
        }
    }
}

/// An error in words people understand, and whether trying again can help.
fn explain(service: Service, status: u16, answer: &Value) -> (String, bool) {
    let name = service.name();
    let error = &answer["error"];
    let code = error["code"].as_str().or(error["status"].as_str());
    let detail = error["message"].as_str().unwrap_or_default();
    let paid = matches!(
        code,
        Some("insufficient_quota" | "credit_balance_exhausted" | "billing_hard_limit_reached")
    );
    if status == 401 || status == 403 || detail.contains("API key not valid") {
        let text = format!("{name} did not accept your API key. Change it in Settings.");
        return (text, false);
    }
    if paid {
        let text = format!("Your {name} account has no credit left. Add credit, then try again.");
        return (text, false);
    }
    match status {
        429 => (
            format!("{name}'s limit for your key is reached. Wait a little and try again."),
            true,
        ),
        500..=599 => (
            format!("{name} has a problem right now. Try again later."),
            true,
        ),
        404 => (
            format!("Your {name} key cannot use this model yet. {detail}"),
            false,
        ),
        _ => (
            format!("{name} answered with error {status}. {detail}"),
            false,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_file::tests::write_call;

    fn span(from_s: f32, to_s: f32) -> Span {
        ((from_s * 50.0) as usize, (to_s * 50.0) as usize)
    }

    fn call(name: &str, turns: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("hush-{name}-{}.ogg", std::process::id()));
        write_call(&path, turns);
        path
    }

    #[test]
    fn finds_who_speaks_and_skips_the_silence() {
        let quiet = -70.0;
        let mut me = vec![quiet; 1000];
        let mut them = vec![-120.0; 1000];
        me[100..200].fill(-22.0);
        // A breath in the middle of a sentence, a click, and an echo of them.
        me[140..150].fill(quiet);
        me[300..303].fill(-20.0);
        them[500..700].fill(-20.0);
        me[500..700].fill(-48.0);
        assert_eq!(speech(&me, &them), vec![(90, 210)]);
        assert_eq!(speech(&them, &me), vec![(490, 710)]);
        assert!(speech(&[-120.0; 50], &them).is_empty());
    }

    #[test]
    fn a_turn_ends_when_the_other_one_answers() {
        let mine = [
            span(0.0, 2.0),
            span(3.0, 4.0),
            span(6.0, 7.0),
            span(20.0, 21.0),
        ];
        let theirs = [span(4.2, 5.8)];
        assert_eq!(
            turns(&mine, &theirs, 10_000),
            vec![span(0.0, 4.0), span(6.0, 7.0), span(20.0, 21.0)]
        );
    }

    #[test]
    fn a_moment_in_the_joined_audio_is_found_in_the_recording() {
        let clip = Clip {
            side: Side::Me,
            parts: vec![span(10.0, 12.0), span(60.0, 63.0)],
        };
        assert_eq!(clip.place(0), (0, 10_000));
        assert_eq!(clip.place(1500), (0, 11_500));
        // 2 s of speech and 0.4 s of silence came before the second part.
        assert_eq!(clip.place(2400), (1, 60_000));
        assert_eq!(clip.place(3400), (1, 61_000));
        assert_eq!(clip.place(99_000), (1, 63_000));
        let clips = pack(Side::Me, &[(0, 900), (1000, 1100)], 400);
        let lengths: Vec<usize> = clips
            .iter()
            .map(|c| c.parts.iter().map(|(f, t)| t - f).sum())
            .collect();
        // The rest of the first span and the short second one share a clip.
        assert_eq!(lengths, [400, 400, 200]);
    }

    #[test]
    fn sends_only_speech() {
        let path = call("clips", "mm......tt......mm");
        let mine = vec![span(0.0, 2.0), span(16.0, 18.0)];
        let clips = vec![
            Clip {
                side: Side::Me,
                parts: mine,
            },
            Clip {
                side: Side::Them,
                parts: vec![span(8.0, 10.0)],
            },
        ];
        let audio = encode(&path, &clips).unwrap();
        for (bytes, seconds) in audio.iter().zip([4.4, 2.0]) {
            let copy = path.with_extension("part.ogg");
            std::fs::write(&copy, bytes).unwrap();
            let length = voice_file::duration_ms(&copy).unwrap() as f32 / 1000.0;
            assert!((length - seconds).abs() < 0.1, "{length} s for {seconds} s");
            // 24 kbit/s: about 3 kB a second.
            assert!(bytes.len() < 5000 * 5, "{} bytes", bytes.len());
            let _ = std::fs::remove_file(copy);
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn words_become_lines_at_their_real_time() {
        let clip = Clip {
            side: Side::Them,
            parts: vec![span(10.0, 12.0), span(60.0, 63.0)],
        };
        let word = |w: &str, from: f32, to: f32| json!({ "word": w, "startOffset": format!("{from:.3}s"), "endOffset": format!("{to:.3}s") });
        let answer = json!({ "candidates": [{ "content": { "parts": [{ "audioTranscription": {
            "text": "Hello, there. Yes, it works!", "languageCode": "en",
            "words": [word("Hello", 0.1, 0.5), word("there", 0.6, 2.4),
                      word("Yes", 2.5, 2.8), word("it", 2.9, 3.0), word("works", 3.0, 3.4)],
        } }] } }] });
        let (lines, languages) = google_lines(&clip, &answer);
        assert_eq!(languages, ["en"]);
        let short: Vec<_> = lines
            .iter()
            .map(|l| (l.from, l.to, l.text.as_str()))
            .collect();
        assert_eq!(
            short,
            [
                (10_100, 12_000, "Hello, there."),
                (60_100, 61_000, "Yes, it works!")
            ]
        );
    }

    #[test]
    fn errors_say_what_to_do() {
        let no_credit = json!({ "error": { "code": "insufficient_quota", "message": "x" } });
        let (text, again) = explain(Service::OpenAi, 429, &no_credit);
        assert!(text.contains("credit") && !again);
        assert!(explain(Service::OpenAi, 429, &json!({})).1);
        let bad = json!({ "error": { "status": "INVALID_ARGUMENT", "message": "API key not valid. Please pass a valid API key." } });
        assert!(explain(Service::Google, 400, &bad)
            .0
            .contains("did not accept your API key"));
    }

    /// `HUSH_TEST_GEMINI_KEY=… HUSH_TEST_CALL=<recording.ogg> cargo test -p hush-ai transcribes_a_call -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn transcribes_a_call() {
        let (Ok(key), Ok(path)) = (
            std::env::var("HUSH_TEST_GEMINI_KEY"),
            std::env::var("HUSH_TEST_CALL"),
        ) else {
            return;
        };
        let transcript = run(Path::new(&path), Service::Google, &key, |_| {}).unwrap();
        println!("{:?}", transcript.languages);
        for line in &transcript.lines {
            println!(
                "{:>6} {:>6} {:?}: {}",
                line.from, line.to, line.side, line.text
            );
        }
        for (id, strong) in [("notes", false), ("between-the-lines", true)] {
            let prompt = crate::insights::PRESETS
                .iter()
                .find(|p| p.id == id)
                .unwrap();
            let made =
                crate::insights::run(&transcript, prompt.text, Service::Google, &key, strong);
            let made = made.unwrap();
            println!(
                "--- {} ({}, {:?})\n{}",
                prompt.name, made.model, made.tokens, made.text
            );
        }
    }
}
