//! Meeting recordings: your voice and theirs, on this computer.
//!
//! One thread writes the audio while a recording runs and otherwise looks once a second whether
//! a call starts that should be recorded. Each recording has a folder with the audio, what is
//! known about it, its transcript and its insights.
use crate::{
    audio::bus::{self, Buses, Reader, Subscription},
    calendar::Calendar,
    engine::Engine,
    insights,
    listen::{self, Listener},
    settings::Settings,
    transcribe::{self, Line, Service, Transcript},
    voice_file::{self, VoiceWriter, STEP_MS},
};
use eyre::{eyre, Result, WrapErr};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

/// When Hush records by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordAuto {
    Off,
    /// Calls during a calendar meeting that has a call link.
    Meetings,
    /// Every call that uses Hush AI Microphone.
    Calls,
}

/// A prompt the user wrote.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub text: String,
}

/// What is different for one meeting (and its repeats).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeetingRule {
    /// Record it, or never; `None` follows the general choice.
    pub record: Option<bool>,
    /// The prompt for its insights; `None` is the default one.
    pub prompt: Option<String>,
}

/// The name a repeating meeting has every time: its id without the date.
pub fn series(meeting: &str) -> &str {
    meeting
        .rsplit_once('@')
        .map_or(meeting, |(series, _)| series)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Transcribing,
    Thinking,
}

/// Work on a recording that is going on.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub stage: Stage,
    /// 0 to 1.
    pub progress: f32,
}

/// What the list shows.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    /// Unix time in milliseconds when it started.
    pub id: i64,
    /// `None` while it runs, and after a crash until the next start.
    pub duration: Option<u64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub meeting: Option<String>,
    #[serde(default)]
    pub meeting_title: Option<String>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub starred: bool,
    /// Whose voice is in it.
    #[serde(default)]
    pub me: bool,
    #[serde(default)]
    pub them: bool,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub transcribed: bool,
    #[serde(default)]
    pub insights: usize,
    /// The start of its first insight or of the transcript.
    #[serde(default)]
    pub preview: String,
    #[serde(skip_deserializing)]
    pub job: Option<Job>,
    /// Why the last transcript or insight failed.
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Insight {
    pub id: i64,
    pub prompt: String,
    pub name: String,
    pub model: String,
    pub text: String,
    pub tokens: (u64, u64),
}

/// A recording with everything in it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub recording: Recording,
    pub lines: Vec<Line>,
    pub service: Option<Service>,
    pub insights: Vec<Insight>,
}

/// What the windows show while recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderInfo {
    pub on: bool,
    pub id: Option<i64>,
    pub title: Option<String>,
    /// Hush started it.
    pub auto: bool,
    /// Whose voice was heard so far.
    pub me: bool,
    pub them: bool,
    /// Their voice can be recorded: always, except on a Mac whose calls do not use Hush AI Speaker.
    pub theirs_possible: bool,
    pub message: Option<String>,
}

enum Command {
    Start,
    /// Stop, then answer: the app may be about to quit.
    Stop(Option<mpsc::Sender<()>>),
}

pub struct Recorder {
    commands: mpsc::Sender<Command>,
    on: AtomicBool,
    info: Mutex<RecorderInfo>,
    dir: PathBuf,
    /// Newest first; `None` until first read.
    list: Mutex<Option<Vec<Recording>>>,
    openai: Mutex<Option<String>>,
    openai_path: PathBuf,
}

const AUDIO: &str = "audio.ogg";

/// A call must last this long before Hush records it, and be over this long before it stops.
const CALL_STARTS: Duration = Duration::from_secs(3);
const CALL_ENDS: Duration = Duration::from_secs(15);
/// Shorter automatic recordings are not kept: a wrong number, a microphone test.
const KEEP_MS: u64 = 20_000;
const LONGEST: Duration = Duration::from_secs(8 * 3600);
/// Written this long after it was heard, so both voices have arrived.
const BEHIND: Duration = Duration::from_millis(500);

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    key: Option<String>,
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec(value)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

impl Recorder {
    pub fn new(app: &AppHandle) -> Result<Arc<Self>> {
        let data = app.path().app_data_dir().unwrap_or_default();
        let openai_path = app
            .path()
            .app_config_dir()
            .unwrap_or_default()
            .join("openai.json");
        let (commands, inbox) = mpsc::channel();
        let recorder = Arc::new(Self {
            commands,
            on: AtomicBool::new(false),
            info: Mutex::default(),
            dir: data.join("recordings"),
            list: Mutex::new(None),
            openai: Mutex::new(read_json::<Stored>(&openai_path).and_then(|s| s.key)),
            openai_path,
        });
        let (app, own) = (app.clone(), recorder.clone());
        thread::Builder::new()
            .name("hush-recorder".into())
            .spawn(move || own.run(&app, &inbox))?;
        Ok(recorder)
    }

    /// Recording needs the microphone, whether or not an app uses it.
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    pub fn info(&self) -> RecorderInfo {
        self.info.lock().unwrap().clone()
    }

    pub fn start(&self) {
        let _ = self.commands.send(Command::Start);
    }

    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop(None));
    }

    /// Finish the file before the app quits.
    pub fn close(&self, patience: Duration) {
        let (done, closed) = mpsc::channel();
        if self.is_on() && self.commands.send(Command::Stop(Some(done))).is_ok() {
            let _ = closed.recv_timeout(patience);
        }
    }

    fn set_info(&self, app: &AppHandle, info: RecorderInfo) {
        self.on.store(info.on, Ordering::Release);
        let mut current = self.info.lock().unwrap();
        if *current == info {
            return;
        }
        let switched = current.on != info.on;
        *current = info.clone();
        drop(current);
        let _ = app.emit("recorder", info);
        if switched {
            crate::tray::update_recording(app, self.is_on());
        }
    }

    // ------------------------------------------------------------ The thread

    fn run(&self, app: &AppHandle, inbox: &mpsc::Receiver<Command>) {
        self.recover();
        let mut session: Option<Session> = None;
        let mut call = Call::default();
        let mut cleaned: Option<Instant> = None;
        loop {
            let wait = Duration::from_millis(if session.is_some() { 100 } else { 1000 });
            let command = match inbox.recv_timeout(wait) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            let settings = app.state::<crate::AppState>().settings();
            let in_use = app.state::<Arc<Engine>>().state().in_use;
            call.see(in_use, Instant::now());
            match command {
                Some(Command::Start) if session.is_none() => {
                    session = self.begin(app, false, in_use);
                }
                Some(Command::Start) => {}
                Some(Command::Stop(done)) => {
                    // The user decided about this call.
                    call.decided = true;
                    if let Some(session) = session.take() {
                        self.end(app, session, &settings, None);
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
                None if session.is_none()
                    && call.wants_recording()
                    && self.should_record(app, &settings) =>
                {
                    call.decided = true;
                    session = self.begin(app, true, true);
                }
                None => {}
            }
            if let Some(running) = &mut session {
                let result = running.step(app);
                let over = (running.in_call && call.is_over(Instant::now()))
                    || running.started.elapsed() > LONGEST;
                self.set_info(app, running.info());
                let problem = result.err().map(|error| {
                    log::error!("Recording: {error:#}");
                    format!("The recording stopped: {error:#}")
                });
                if over || problem.is_some() {
                    if let Some(session) = session.take() {
                        self.end(app, session, &settings, problem);
                    }
                }
            } else if cleaned.is_none_or(|at| at.elapsed() > Duration::from_secs(3600)) {
                cleaned = Some(Instant::now());
                self.clean_up(app, settings.record_keep_days);
            }
        }
    }

    fn should_record(&self, app: &AppHandle, settings: &Settings) -> bool {
        let meeting = app.state::<Arc<Calendar>>().current();
        let rule = meeting
            .as_ref()
            .and_then(|m| settings.meeting_rules.get(series(&m.id)))
            .and_then(|rule| rule.record);
        rule.unwrap_or(match settings.record_auto {
            RecordAuto::Off => false,
            RecordAuto::Meetings => meeting.is_some_and(|m| m.app.is_some()),
            RecordAuto::Calls => true,
        })
    }

    fn begin(&self, app: &AppHandle, auto: bool, in_call: bool) -> Option<Session> {
        match Session::open(app, &self.dir, auto, in_call) {
            Ok(session) => {
                // The engine opens the microphone for it.
                self.set_info(app, session.info());
                Some(session)
            }
            Err(error) => {
                log::error!("Cannot record: {error:#}");
                let message = Some(format!("Hush cannot record: {error:#}"));
                self.set_info(
                    app,
                    RecorderInfo {
                        message,
                        ..Default::default()
                    },
                );
                None
            }
        }
    }

    fn end(&self, app: &AppHandle, session: Session, settings: &Settings, problem: Option<String>) {
        let (auto, dir) = (session.auto, session.dir.clone());
        let recording = session.close();
        self.set_info(
            app,
            RecorderInfo {
                message: problem,
                ..Default::default()
            },
        );
        let recording = match recording {
            Ok(recording) => recording,
            Err(error) => {
                log::error!("Cannot finish the recording: {error:#}");
                return;
            }
        };
        let short = recording.duration.unwrap_or(0) < KEEP_MS;
        if (auto && short) || recording.duration == Some(0) {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        let id = recording.id;
        self.with_list(|list| list.insert(0, recording));
        self.publish(app);
        if settings.record_process && !short {
            self.process(app, id, Task::Everything);
        }
    }

    // ------------------------------------------------------------ The library

    fn folder(&self, id: i64) -> PathBuf {
        self.dir.join(id.to_string())
    }

    pub fn audio(&self, id: i64) -> PathBuf {
        self.folder(id).join(AUDIO)
    }

    fn with_list<T>(&self, change: impl FnOnce(&mut Vec<Recording>) -> T) -> T {
        let mut list = self.list.lock().unwrap();
        let list = list.get_or_insert_with(|| {
            let mut found: Vec<Recording> = std::fs::read_dir(&self.dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| read_json(&entry.path().join("recording.json")))
                .filter(|r: &Recording| r.duration.is_some())
                .collect();
            found.sort_by_key(|r| std::cmp::Reverse(r.id));
            found
        });
        change(list)
    }

    /// Recordings a crash or a power cut interrupted.
    fn recover(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path().join("recording.json");
            let Some(mut recording) = read_json::<Recording>(&path) else {
                continue;
            };
            if recording.duration.is_some() {
                continue;
            }
            let audio = entry.path().join(AUDIO);
            recording.duration = Some(voice_file::duration_ms(&audio).unwrap_or(0));
            recording.bytes = std::fs::metadata(&audio).map_or(0, |m| m.len());
            // Unknown, so do not claim that a voice is missing.
            (recording.me, recording.them) = (true, true);
            if let Err(error) = write_json(&path, &recording) {
                log::warn!("Cannot recover a recording: {error:#}");
            }
        }
        *self.list.lock().unwrap() = None;
    }

    pub fn list(&self) -> Vec<Recording> {
        self.with_list(|list| list.clone())
    }

    fn publish(&self, app: &AppHandle) {
        let _ = app.emit("recordings", self.list());
    }

    /// Change one recording, save it and show it.
    fn change(&self, app: &AppHandle, id: i64, change: impl FnOnce(&mut Recording)) -> Result<()> {
        let recording = self.with_list(|list| {
            let recording = list.iter_mut().find(|r| r.id == id)?;
            change(recording);
            Some(recording.clone())
        });
        let recording = recording.ok_or_else(|| eyre!("This recording was deleted."))?;
        write_json(&self.folder(id).join("recording.json"), &recording)?;
        self.publish(app);
        Ok(())
    }

    pub fn get(&self, id: i64) -> Result<Detail> {
        let recording = self
            .with_list(|list| list.iter().find(|r| r.id == id).cloned())
            .ok_or_else(|| eyre!("This recording was deleted."))?;
        let folder = self.folder(id);
        let transcript: Option<Transcript> = read_json(&folder.join("transcript.json"));
        Ok(Detail {
            recording,
            service: transcript.as_ref().map(|t| t.service),
            lines: transcript.map(|t| t.lines).unwrap_or_default(),
            insights: read_json(&folder.join("insights.json")).unwrap_or_default(),
        })
    }

    pub fn rename(&self, app: &AppHandle, id: i64, title: &str) -> Result<()> {
        let title = title.trim();
        self.change(app, id, |r| {
            r.title = (!title.is_empty()).then(|| title.chars().take(120).collect());
        })
    }

    pub fn star(&self, app: &AppHandle, id: i64, on: bool) -> Result<()> {
        self.change(app, id, |r| r.starred = on)
    }

    pub fn delete(&self, app: &AppHandle, id: i64) -> Result<()> {
        let known = self.with_list(|list| {
            let before = list.len();
            list.retain(|r| r.id != id);
            before != list.len()
        });
        if known {
            std::fs::remove_dir_all(self.folder(id)).wrap_err("Cannot delete the recording")?;
        }
        self.publish(app);
        Ok(())
    }

    /// Delete recordings older than the user keeps them, except starred ones.
    fn clean_up(&self, app: &AppHandle, days: u32) {
        if days == 0 {
            return;
        }
        let oldest = chrono::Utc::now().timestamp_millis() - i64::from(days) * 86_400_000;
        let old: Vec<i64> = self.with_list(|list| {
            list.iter()
                .filter(|r| r.id < oldest && !r.starred && r.job.is_none())
                .map(|r| r.id)
                .collect()
        });
        for id in old {
            if let Err(error) = self.delete(app, id) {
                log::warn!("{error:#}");
            }
        }
    }

    /// The audio in a form the web view plays.
    pub fn playable(&self, id: i64) -> Result<PathBuf> {
        let audio = self.audio(id);
        if !cfg!(target_os = "macos") {
            return Ok(audio);
        }
        let caf = audio.with_extension("caf");
        if !caf.exists() {
            voice_file::to_caf(&audio, &caf)?;
        }
        Ok(caf)
    }

    /// Everything as one Markdown text.
    pub fn markdown(&self, id: i64) -> Result<String> {
        let detail = self.get(id)?;
        let recording = &detail.recording;
        let title = recording
            .title
            .as_ref()
            .or(recording.meeting_title.as_ref())
            .map_or("Call", String::as_str);
        let at = chrono::DateTime::from_timestamp_millis(id)
            .map(|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"));
        let minutes = recording.duration.unwrap_or(0).div_ceil(60_000);
        let mut text = format!("# {title}\n\n");
        if let Some(at) = at {
            text.push_str(&format!("{at} · {minutes} min\n"));
        }
        for insight in &detail.insights {
            text.push_str(&format!("\n# {}\n\n{}\n", insight.name, insight.text));
        }
        if !detail.lines.is_empty() {
            text.push_str("\n# Transcript\n\n");
        }
        for line in &detail.lines {
            let who = if line.side == crate::conversation::Side::Me {
                "Me"
            } else {
                "Them"
            };
            let seconds = line.from / 1000;
            let (m, s) = (seconds / 60, seconds % 60);
            text.push_str(&format!("**{who}** [{m}:{s:02}] {}\n\n", line.text));
        }
        Ok(text)
    }

    // ------------------------------------------------------------ Transcripts and insights

    pub fn openai_hint(&self) -> Option<String> {
        let key = self.openai.lock().unwrap().clone()?;
        let start = key.char_indices().rev().nth(3).map_or(0, |(i, _)| i);
        Some(key[start..].to_string())
    }

    /// Check an OpenAI key, then keep it.
    pub fn set_openai_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if key.len() < 20 || key.contains(char::is_whitespace) {
            return Err(eyre!("This does not look like an OpenAI API key."));
        }
        transcribe::check_openai(key)?;
        if let Some(dir) = self.openai_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let key = Some(key.to_string());
        write_json(&self.openai_path, &Stored { key: key.clone() })?;
        *self.openai.lock().unwrap() = key;
        Ok(())
    }

    pub fn remove_openai_key(&self) {
        let _ = std::fs::remove_file(&self.openai_path);
        *self.openai.lock().unwrap() = None;
    }

    fn key(&self, app: &AppHandle, service: Service) -> Result<String> {
        match service {
            Service::Google => app.state::<Arc<crate::translate::Translator>>().key(),
            Service::OpenAi => self.openai.lock().unwrap().clone(),
        }
        .ok_or_else(|| eyre!("Add your {} API key in Settings first.", service.name()))
    }

    /// Transcribe, or make an insight, on a thread of its own.
    pub fn process(&self, app: &AppHandle, id: i64, task: Task) {
        let stage = match task {
            Task::Insight(_) => Stage::Thinking,
            _ => Stage::Transcribing,
        };
        // One job for each recording at a time.
        let free = self.with_list(|list| match list.iter_mut().find(|r| r.id == id) {
            Some(recording) if recording.job.is_none() => {
                recording.job = Some(Job {
                    stage,
                    progress: 0.0,
                });
                recording.problem = None;
                true
            }
            _ => false,
        });
        if !free {
            return;
        }
        self.publish(app);
        let app = app.clone();
        let _ = thread::Builder::new()
            .name("hush-transcribe".into())
            .spawn(move || {
                let recorder = app.state::<Arc<Recorder>>().inner().clone();
                let result = recorder.work(&app, id, task);
                let saved = recorder.change(&app, id, |recording| {
                    recording.job = None;
                    recording.problem = result.as_ref().err().map(|e| format!("{e:#}"));
                });
                if let Err(error) = result.and(saved) {
                    log::warn!("Recording {id}: {error:#}");
                }
            });
    }

    fn work(&self, app: &AppHandle, id: i64, task: Task) -> Result<()> {
        let settings = app.state::<crate::AppState>().settings();
        let service = settings.record_service;
        let key = self.key(app, service)?;
        let folder = self.folder(id);
        let path = folder.join("transcript.json");
        let mut transcript: Option<Transcript> = read_json(&path);
        if transcript.is_none() || matches!(task, Task::Transcript) {
            let show = |progress: f32| {
                self.with_list(|list| {
                    if let Some(job) = list
                        .iter_mut()
                        .find(|r| r.id == id)
                        .and_then(|r| r.job.as_mut())
                    {
                        job.stage = Stage::Transcribing;
                        job.progress = progress;
                    }
                });
                self.publish(app);
            };
            let made = transcribe::run(&folder.join(AUDIO), service, &key, show)?;
            write_json(&path, &made)?;
            let words = made.lines.iter().map(|l| l.text.as_str());
            let start: String = words
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(140)
                .collect();
            self.change(app, id, |recording| {
                recording.transcribed = true;
                if recording.insights == 0 {
                    recording.preview = start;
                }
            })?;
            transcript = Some(made);
        }
        let prompt = match task {
            Task::Transcript => return Ok(()),
            Task::Insight(prompt) => prompt,
            Task::Everything => {
                let meeting = self.get(id)?.recording.meeting;
                meeting
                    .and_then(|m| settings.meeting_rules.get(series(&m))?.prompt.clone())
                    .unwrap_or_else(|| settings.insight_prompt.clone())
            }
        };
        let Some(transcript) = transcript else {
            return Ok(());
        };
        let (prompt, name, text) = find_prompt(&settings, &prompt);
        self.with_list(|list| {
            if let Some(recording) = list.iter_mut().find(|r| r.id == id) {
                recording.job = Some(Job {
                    stage: Stage::Thinking,
                    progress: 0.0,
                });
            }
        });
        self.publish(app);
        let made = insights::run(&transcript, &text, service, &key, settings.insight_strong)?;
        let insights = folder.join("insights.json");
        let mut all: Vec<Insight> = read_json(&insights).unwrap_or_default();
        // A new answer to the same prompt replaces the old one.
        all.retain(|i| i.prompt != prompt);
        all.insert(
            0,
            Insight {
                id: chrono::Utc::now().timestamp_millis(),
                prompt,
                name,
                model: made.model.into(),
                text: made.text,
                tokens: made.tokens,
            },
        );
        write_json(&insights, &all)?;
        self.change(app, id, |recording| {
            recording.insights = all.len();
            recording.preview = preview(&all[0].text);
        })
    }

    pub fn delete_insight(&self, app: &AppHandle, id: i64, insight: i64) -> Result<()> {
        let path = self.folder(id).join("insights.json");
        let mut all: Vec<Insight> = read_json(&path).unwrap_or_default();
        all.retain(|i| i.id != insight);
        write_json(&path, &all)?;
        self.change(app, id, |recording| recording.insights = all.len())
    }
}

/// The first words of an insight, without its headings.
fn preview(markdown: &str) -> String {
    let words = markdown
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            line.trim_start_matches(['-', '*', ' ', '[', ']'])
                .replace("**", "")
        });
    words
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(140)
        .collect()
}

/// A prompt by id: the user's own, a preset, or the default when it was deleted.
fn find_prompt(settings: &Settings, id: &str) -> (String, String, String) {
    if let Some(own) = settings.prompts.iter().find(|p| p.id == id) {
        return (own.id.clone(), own.name.clone(), own.text.clone());
    }
    let preset = insights::PRESETS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&insights::PRESETS[0]);
    (preset.id.into(), preset.name.into(), preset.text.into())
}

pub enum Task {
    Transcript,
    /// One prompt; transcribes first if needed.
    Insight(String),
    /// A transcript, then the meeting's prompt.
    Everything,
}

/// Follows whether a call goes on. Kept apart from the devices to test it.
#[derive(Default)]
struct Call {
    since: Option<Instant>,
    last: Option<Instant>,
    now: Option<Instant>,
    /// This call is, or was, recorded, or the user stopped its recording.
    decided: bool,
}

impl Call {
    fn see(&mut self, in_use: bool, now: Instant) {
        self.now = Some(now);
        if in_use {
            self.since.get_or_insert(now);
            self.last = Some(now);
        } else if self.is_over(now) {
            *self = Self::default();
        }
    }

    /// Muting or switching devices can close the microphone for a moment.
    fn is_over(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|last| now.saturating_duration_since(last) > CALL_ENDS)
    }

    fn wants_recording(&self) -> bool {
        let lasted = match (self.since, self.last) {
            (Some(since), Some(last)) => last.saturating_duration_since(since),
            _ => Duration::ZERO,
        };
        !self.decided && lasted >= CALL_STARTS && self.last == self.now
    }
}

/// One voice on its way to the file.
struct Track {
    reader: Reader,
    _subscription: Subscription,
}

impl Track {
    fn new(bus: &Arc<bus::Bus>, at: Instant) -> Result<Self> {
        let (mut reader, subscription) = bus.subscribe(5.0)?;
        reader.start_at(at);
        Ok(Self {
            reader,
            _subscription: subscription,
        })
    }

    /// One step of sound; what did not arrive in time is silence.
    fn read(&mut self, out: &mut [f32]) {
        let mut filled = 0;
        while filled < out.len() {
            let Some(sample) = self.reader.next() else {
                break;
            };
            out[filled] = sample;
            filled += 1;
        }
        out[filled..].fill(0.0);
        self.reader.bridged(out.len() - filled);
    }
}

const STEP: usize = bus::RATE as usize * STEP_MS / 1000;

/// A recording that runs.
struct Session {
    recording: Recording,
    dir: PathBuf,
    auto: bool,
    /// Started during a call: it ends with it.
    in_call: bool,
    started: Instant,
    writer: VoiceWriter<File>,
    steps: u64,
    me: Track,
    /// Calls through Hush AI Speaker: their voice, clean and untranslated.
    them: Track,
    /// Otherwise what the speakers play. macOS has no such thing.
    speakers: Option<Track>,
    via_speaker: bool,
    theirs_possible: bool,
}

impl Session {
    fn open(app: &AppHandle, library: &Path, auto: bool, in_call: bool) -> Result<Self> {
        let id = chrono::Utc::now().timestamp_millis();
        let dir = library.join(id.to_string());
        std::fs::create_dir_all(&dir).wrap_err("cannot make a folder for it")?;
        let meeting = app.state::<Arc<Calendar>>().current();
        let recording = Recording {
            id,
            duration: None,
            title: None,
            meeting: meeting.as_ref().map(|m| m.id.clone()),
            meeting_title: meeting.as_ref().map(|m| m.title.clone()),
            app: meeting.as_ref().and_then(|m| m.app).map(str::to_string),
            starred: false,
            me: false,
            them: false,
            bytes: 0,
            transcribed: false,
            insights: 0,
            preview: String::new(),
            job: None,
            problem: None,
        };
        write_json(&dir.join("recording.json"), &recording)?;
        let writer = VoiceWriter::recording(File::create(dir.join(AUDIO))?)?;
        let buses = app.state::<Buses>();
        let started = Instant::now();
        Ok(Self {
            recording,
            dir,
            auto,
            in_call,
            started,
            writer,
            steps: 0,
            me: Track::new(&buses.me, started)?,
            them: Track::new(&buses.them, started)?,
            speakers: match cfg!(target_os = "macos") {
                true => None,
                false => Some(Track::new(&buses.speakers, started)?),
            },
            via_speaker: false,
            theirs_possible: true,
        })
    }

    /// Write everything that was heard until a moment ago.
    fn step(&mut self, app: &AppHandle) -> Result<()> {
        let listening = app.state::<Arc<Listener>>().info();
        let speaker = listening.mode == listen::Mode::Speaker;
        self.theirs_possible = speaker || self.speakers.is_some();
        if speaker && listening.running && listening.active && !self.via_speaker {
            self.via_speaker = true;
            self.speakers = None;
        }
        let due = self.started.elapsed().saturating_sub(BEHIND);
        self.write_until(due.as_millis() as u64 / STEP_MS as u64)
    }

    fn write_until(&mut self, steps: u64) -> Result<()> {
        let (mut me, mut them) = ([0f32; STEP], [0f32; STEP]);
        let mut both = [0f32; STEP * 2];
        while self.steps < steps {
            self.me.read(&mut me);
            self.them.read(&mut them);
            if let (Some(speakers), false) = (&mut self.speakers, self.via_speaker) {
                speakers.read(&mut them);
            }
            for (pair, (l, r)) in both.as_chunks_mut().0.iter_mut().zip(me.iter().zip(&them)) {
                *pair = [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)];
            }
            // -46 dB: a voice, not the hiss of a line.
            let heard = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>() / STEP as f32 > 2.5e-5;
            self.recording.me |= heard(&me);
            self.recording.them |= heard(&them);
            self.writer.write(&both).wrap_err("the disk may be full")?;
            self.steps += 1;
        }
        Ok(())
    }

    fn info(&self) -> RecorderInfo {
        RecorderInfo {
            on: true,
            id: Some(self.recording.id),
            title: self.recording.meeting_title.clone(),
            auto: self.auto,
            me: self.recording.me,
            them: self.recording.them,
            theirs_possible: self.theirs_possible,
            message: None,
        }
    }

    fn close(mut self) -> Result<Recording> {
        let end = self.started.elapsed().as_millis() as u64 / STEP_MS as u64;
        let rest = self.write_until(end);
        self.recording.duration = Some(self.steps * STEP_MS as u64);
        let finished = self.writer.finish();
        self.recording.bytes =
            std::fs::metadata(self.dir.join(AUDIO)).map_or(0, |metadata| metadata.len());
        write_json(&self.dir.join("recording.json"), &self.recording)?;
        if let Err(error) = rest.and(finished.map(|_| ())) {
            // What was written before is still a good recording.
            log::warn!("The end of the recording is missing: {error:#}");
        }
        Ok(self.recording)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeating_meeting_keeps_its_choices() {
        assert_eq!(series("abc@google.com@1766570400"), "abc@google.com");
        assert_eq!(series("plain"), "plain");
    }

    #[test]
    fn follows_calls_and_respects_a_stop() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut call = Call::default();
        call.see(false, at(0));
        assert!(!call.wants_recording());
        call.see(true, at(1));
        assert!(!call.wants_recording(), "a microphone test is no call");
        call.see(true, at(5));
        assert!(call.wants_recording());
        call.decided = true;
        // A short drop does not make it a new call.
        call.see(false, at(10));
        call.see(true, at(15));
        assert!(!call.wants_recording() && !call.is_over(at(15)));
        call.see(false, at(31));
        assert!(call.is_over(at(31)));
        call.see(true, at(40));
        call.see(true, at(44));
        assert!(call.wants_recording(), "the next call");
    }

    #[test]
    fn previews_skip_the_markup() {
        let text = "## Summary\nWe ship **Friday**.\n\n## Next steps\n- [ ] Ana: tests";
        assert_eq!(preview(text), "We ship Friday. Ana: tests");
    }

    #[test]
    fn a_deleted_prompt_falls_back_to_notes() {
        let mut settings = Settings::default();
        settings.prompts.push(Prompt {
            id: "own-1".into(),
            name: "Mine".into(),
            text: "Do it".into(),
        });
        assert_eq!(find_prompt(&settings, "own-1").1, "Mine");
        assert_eq!(find_prompt(&settings, "sales").1, "Sales call");
        assert_eq!(find_prompt(&settings, "gone").1, "Meeting notes");
    }
}
