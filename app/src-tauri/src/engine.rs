//! Noise cancellation on and off: one live session at a time, its meters, and recovery.
//!
//! The live session (`audio::live_io`) opens the microphone, runs the model on its own
//! thread and writes to the Hush AI Microphone. This module starts and stops it, restarts it
//! when settings change, retries after device errors and sends state and meter events to the
//! windows. It also builds the model that Studio uses for files.
//!
//! **On demand.** Hush stays ready all day, but the microphone and the model run only while an
//! app records Hush AI Microphone ([`endpoints::in_use`]). Between calls the session is closed:
//! no microphone indicator and almost no CPU. The model stays loaded, so a call starts fast.
//!
//! **Threads.** One thread owns the session and everything about it. Other threads send it
//! [`Command`]s and never wait for an answer: opening an audio device can take seconds, or hang
//! in a driver, and the windows must keep working. What they read ([`Engine::state`]) sits
//! behind a lock that is only held to copy it.
use crate::audio::audio_io::{
    devices, Message, ModelKind, Selection, Sender, Settings as AudioSettings,
};
use crate::audio::endpoints::{self, Follow, Own};
use crate::audio::live_io::{self, control::StopReason, LiveSession, Preloaded, StopReport};
use crate::settings::{Engine as Model, Settings};
use hush_core::live::LiveMeters;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

/// How often to ask whether an app uses Hush AI Microphone. Apps open the microphone when a
/// call connects, so a fifth of a second is not noticed.
const DEMAND_EVERY: Duration = Duration::from_millis(200);
/// Keep the microphone open this long after the last app let go of it: apps close and reopen
/// it when people change settings or go from a waiting room into the call.
const HOLD: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Off,
    Starting,
    On,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineState {
    pub status: Status,
    pub message: Option<String>,
    /// The model of the current or last session.
    pub engine: Model,
    /// The session removes noise. `false` while it passes the voice through as it is.
    pub noise: bool,
    /// Ready, with the microphone closed: it opens when an app uses Hush AI Microphone.
    pub standby: bool,
    /// Another app records Hush AI Microphone now, as far as the system can tell.
    pub in_use: bool,
    pub threads: usize,
    pub input_rate: u32,
    pub model_rate: u32,
    pub output_rate: u32,
}

impl EngineState {
    /// What the tray shows: a pass-through session (noise cancellation off) is off.
    pub fn shown(&self) -> Status {
        if self.noise || self.status == Status::Error {
            self.status
        } else {
            Status::Off
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meters {
    /// Peak levels since the last reading, 0 to 1.
    pub input: f32,
    pub output: f32,
    /// Share of real time the model needs, 0 to 1 (above 1 cannot keep up).
    pub load: f32,
    pub dropped: u64,
}

enum Command {
    /// Be ready, with the current settings: restart a running session.
    Start,
    Stop,
    /// From the session's threads.
    Audio(Message),
    /// Close everything, forget the model, then answer.
    Close(mpsc::Sender<()>),
}

/// The handle the rest of the app uses. Every call returns at once.
pub struct Engine {
    commands: mpsc::Sender<Command>,
    state: Mutex<EngineState>,
    /// The microphone is open, or opening.
    running: AtomicBool,
    meters: Mutex<Option<LiveMeters>>,
    /// Windows that show meters. Meters are not read while this is 0.
    pub viewers: AtomicUsize,
}

/// Friendly text for a failed start.
fn explain(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("in use by another hush") {
        "Another Hush AI window is using the Hush AI Microphone. Close it and try again.".into()
    } else if lower.contains("cable") && lower.contains("not found") {
        "Hush AI Microphone is not set up yet. Open Setup to finish it.".into()
    } else if lower.contains("cannot configure microphone")
        || lower.contains("input device")
        || lower.contains("no real microphone")
    {
        "Your microphone is not available. Check that it is connected, or choose another one."
            .into()
    } else if lower.contains("safetensors")
        || lower.contains("deepfilternet model")
        || lower.contains("model") && lower.contains("no such file")
    {
        "The voice model is missing or damaged. Download it again in Settings.".into()
    } else {
        error.lines().next().unwrap_or(error).to_string()
    }
}

fn reason_text(reason: StopReason) -> &'static str {
    match reason {
        StopReason::Requested => "Stopped.",
        StopReason::InputUnavailable | StopReason::InputError => {
            "Your microphone stopped. Hush AI will try again in a moment."
        }
        StopReason::OutputUnavailable | StopReason::OutputError => {
            "The audio output stopped. Hush AI will try again in a moment."
        }
        StopReason::WorkerFailed => "Processing stopped unexpectedly. Hush AI will restart it.",
    }
}

impl Engine {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let (commands, inbox) = mpsc::channel();
        let engine = Arc::new(Self {
            commands,
            state: Mutex::new(EngineState {
                status: Status::Off,
                message: None,
                engine: Model::DeepFilter,
                noise: false,
                standby: false,
                in_use: false,
                threads: 0,
                input_rate: 0,
                model_rate: 0,
                output_rate: 0,
            }),
            running: AtomicBool::new(false),
            meters: Mutex::new(None),
            viewers: AtomicUsize::new(0),
        });
        let owner = Owner {
            app: app.clone(),
            engine: engine.clone(),
            state: engine.state(),
            session: None,
            id: 0,
            ready: false,
            restart: false,
            closing: None,
            retries: 0,
            retry_at: None,
            demand: Demand::default(),
            model: Default::default(),
            preloading: false,
            translate_stop: None,
        };
        thread::Builder::new()
            .name("hush-engine".into())
            .spawn(move || owner.run(inbox))
            .expect("engine thread");
        let weak = Arc::downgrade(&engine);
        thread::Builder::new()
            .name("hush-meters".into())
            .spawn(move || meter_loop(app, weak))
            .expect("meter thread");
        engine
    }

    pub fn state(&self) -> EngineState {
        self.state.lock().unwrap().clone()
    }

    /// The microphone is open now.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Be ready with the current settings, or restart with them.
    pub fn start(&self) {
        let _ = self.commands.send(Command::Start);
    }

    /// Turn off. The session fades out and closes its devices on its own thread.
    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    /// Close the devices and forget the loaded model: before the app exits, or before its
    /// files change. Waits at most `patience`. [`start`](Self::start) opens again.
    pub fn close(&self, patience: Duration) {
        let (done, closed) = mpsc::channel();
        if self.commands.send(Command::Close(done)).is_ok() {
            let _ = closed.recv_timeout(patience);
        }
    }
}

/// Decides when the microphone should be open. Kept apart from the devices to test it.
#[derive(Default)]
struct Demand {
    /// When an app last needed the microphone.
    needed_at: Option<Instant>,
}

impl Demand {
    /// `in_use` is the system's answer; `None` means it cannot tell, and Hush then keeps the
    /// microphone open. `always` is the user's choice, or a translation that is on.
    fn wants(&mut self, in_use: Option<bool>, always: bool, now: Instant) -> bool {
        if always || in_use != Some(false) {
            self.needed_at = Some(now);
        }
        self.needed_at
            .is_some_and(|at| now.saturating_duration_since(at) < HOLD)
    }

    /// The user turned Hush off: do not hold the microphone for the last call.
    fn forget(&mut self) {
        self.needed_at = None;
    }
}

/// What the engine thread owns.
struct Owner {
    app: AppHandle,
    engine: Arc<Engine>,
    /// The state to show; [`publish`](Self::publish) copies it out.
    state: EngineState,
    session: Option<LiveSession>,
    id: u64,
    /// Hush AI Microphone should work: set up, and not turned off.
    ready: bool,
    /// Start again when the current session has closed.
    restart: bool,
    /// Somebody waits for the devices to close.
    closing: Option<mpsc::Sender<()>>,
    retries: u32,
    retry_at: Option<Instant>,
    demand: Demand,
    /// The loaded model between sessions.
    model: Preloaded,
    preloading: bool,
    /// Stops the current session's translator worker.
    translate_stop: Option<Arc<AtomicBool>>,
}

impl Owner {
    fn run(mut self, inbox: mpsc::Receiver<Command>) {
        loop {
            // Asleep until the next command, or the next time to look for an app.
            let command = if self.ready {
                match inbox.recv_timeout(DEMAND_EVERY) {
                    Ok(command) => Some(command),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match inbox.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                }
            };
            match command {
                Some(Command::Start) => self.start(),
                Some(Command::Stop) => self.stop(),
                Some(Command::Audio(message)) => self.on_message(message),
                Some(Command::Close(done)) => {
                    self.closing = Some(done);
                    self.stop();
                    if self.session.is_none() {
                        self.closed();
                    }
                }
                None => {}
            }
            if self.closing.is_none() {
                self.follow_demand();
            }
        }
    }

    fn settings(&self) -> Settings {
        self.app.state::<crate::AppState>().settings()
    }

    /// Show the state: to the windows, and in the tray. Neither waits for the main thread.
    fn publish(&mut self) {
        {
            let mut shared = self.engine.state.lock().unwrap();
            if *shared == self.state {
                return;
            }
            shared.clone_from(&self.state);
        }
        let _ = self.app.emit("engine", &self.state);
        crate::tray::update_later(&self.app, self.state.shown());
    }

    fn running(&mut self, session: Option<LiveSession>) {
        self.engine
            .running
            .store(session.is_some(), Ordering::Release);
        if session.is_none() {
            *self.engine.meters.lock().unwrap() = None;
        }
        self.session = session;
    }

    fn sender(&self) -> Sender {
        let commands = self.engine.commands.clone();
        Sender::new(move |message| {
            let _ = commands.send(Command::Audio(message));
        })
    }

    fn start(&mut self) {
        self.ready = true;
        self.retry_at = None;
        self.retries = 0;
        let settings = self.settings();
        self.state.engine = settings.engine;
        self.state.noise = settings.enabled;
        if let Some(session) = &self.session {
            self.restart = true;
            session.request_stop(self.sender(), self.id);
            self.publish();
            return;
        }
        // A missing model shows at once, not when the next call starts.
        if self.model_path(&settings).is_none() {
            return self.missing_model();
        }
        self.state.status = Status::On;
        self.state.message = None;
        self.state.standby = true;
        // `follow_demand` runs next. It opens the microphone if an app is waiting for it.
        if !self.wanted(&settings) {
            self.preload(&settings);
            self.publish();
        }
    }

    fn stop(&mut self) {
        self.ready = false;
        self.restart = false;
        self.retries = 0;
        self.retry_at = None;
        self.demand.forget();
        if let Some(session) = &self.session {
            session.request_stop(self.sender(), self.id);
        } else {
            self.off();
        }
    }

    fn off(&mut self) {
        self.state.status = Status::Off;
        self.state.message = None;
        self.state.standby = false;
        self.publish();
    }

    /// Ready, with the microphone closed.
    fn stand_by(&mut self) {
        self.retries = 0;
        self.retry_at = None;
        self.state.status = Status::On;
        self.state.message = None;
        self.state.standby = true;
        self.publish();
    }

    fn missing_model(&mut self) {
        self.state.status = Status::Error;
        self.state.standby = false;
        self.state.message = Some("Download the voice model to turn on Hush AI.".into());
        // Nothing to retry until the model is there: `start` is called then.
        self.ready = false;
        self.publish();
    }

    fn wanted(&mut self, settings: &Settings) -> bool {
        let translating = self
            .app
            .state::<Arc<crate::translate::Translator>>()
            .is_on(crate::conversation::Side::Me);
        let recording = self.app.state::<Arc<crate::recorder::Recorder>>().is_on();
        let always = !settings.on_demand || translating || recording;
        let in_use = endpoints::in_use(Own::Microphone);
        self.state.in_use = in_use == Some(true);
        self.demand.wants(in_use, always, Instant::now())
    }

    /// Open the microphone when an app uses Hush AI Microphone, and close it afterwards.
    fn follow_demand(&mut self) {
        if !self.ready || self.restart {
            return;
        }
        let settings = self.settings();
        let wanted = self.wanted(&settings);
        match (&self.session, wanted) {
            (None, true) => {
                if self.retry_at.is_none_or(|at| Instant::now() >= at) {
                    self.retry_at = None;
                    self.launch(&settings);
                }
            }
            (Some(session), false) if self.state.status != Status::Starting => {
                session.request_stop(self.sender(), self.id);
            }
            // The app gave up while Hush had trouble with a device: nothing to report any more.
            (None, false) if !self.state.standby => self.stand_by(),
            _ => {}
        }
        // The windows also show whether an app listens.
        self.publish();
    }

    /// The model file, or an empty path when none is needed: with noise cancellation off the
    /// voice passes through.
    fn model_path(&self, settings: &Settings) -> Option<PathBuf> {
        if !settings.enabled {
            return Some(PathBuf::new());
        }
        let data_dir = self.app.path().app_data_dir().unwrap_or_default();
        crate::model::find(&data_dir, settings.engine)
    }

    /// The session's settings. Noise cancellation off still feeds Hush AI Microphone: the voice
    /// passes through, so apps keep hearing you without changing their microphone.
    fn audio(&self, settings: &Settings, model: PathBuf) -> AudioSettings {
        let mut audio = audio_settings(settings, model, true);
        audio.bypass = !settings.enabled;
        audio
    }

    /// Load the model now, so the first call does not wait for it.
    fn preload(&mut self, settings: &Settings) {
        if self.preloading || !settings.enabled {
            return;
        }
        let Some(path) = self.model_path(settings) else {
            return;
        };
        let audio = self.audio(settings, path);
        let model = self.model.clone();
        self.preloading = true;
        let commands = self.engine.commands.clone();
        let _ = thread::Builder::new()
            .name("hush-preload".into())
            .spawn(move || {
                if let Err(error) = live_io::preload(&audio, &model) {
                    log::warn!("Cannot load the voice model early: {error:#}");
                }
                let _ = commands.send(Command::Audio(Message::Preloaded));
            });
    }

    fn launch(&mut self, settings: &Settings) {
        self.restart = false;
        self.id += 1;
        self.state.engine = settings.engine;
        self.state.noise = settings.enabled;
        let Some(model) = self.model_path(settings) else {
            return self.missing_model();
        };
        let app = &self.app;
        let (input, notice) = match microphone(settings.input.as_deref()) {
            Ok(found) => found,
            Err(error) => {
                return self.failed(&format!("{error:#}"));
            }
        };
        let output = output_selection(settings);
        let mut audio = self.audio(settings, model);
        audio.preloaded = Some(self.model.clone());
        // Live Translate can switch on at any time during this session.
        let translator = app
            .state::<Arc<crate::translate::Translator>>()
            .inner()
            .clone();
        let (tap, link) = crate::translate::tap(translator.flag(crate::conversation::Side::Me));
        audio.translate = Some(tap);
        let buses = app.state::<crate::audio::bus::Buses>();
        audio.voice = Some(buses.me.clone());
        // With noise cancellation off the microphone passes through as it is, and the meeting
        // app removes the echo itself.
        if settings.echo && settings.enabled {
            match buses.speakers.subscribe(1.0) {
                Ok(far) => audio.far_end = Some(far),
                Err(error) => log::warn!("No echo removal: {error:#}"),
            }
        }
        if let Some(stop) = self.translate_stop.take() {
            stop.store(true, Ordering::Release);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.translate_stop = Some(stop.clone());
        let worker_app = app.clone();
        let _ = thread::Builder::new()
            .name("hush-translate".into())
            .spawn(move || {
                crate::translate::run(worker_app, link, stop, crate::conversation::Side::Me)
            });
        self.state.status = Status::Starting;
        self.state.standby = false;
        self.state.message = notice;
        match live_io::start(input, output, audio, self.sender(), self.id) {
            Ok(session) => {
                self.running(Some(session));
                self.publish();
            }
            Err(error) => self.failed(&format!("{error:#}")),
        }
    }

    fn on_message(&mut self, message: Message) {
        match message {
            Message::Preloaded => self.preloading = false,
            Message::LiveStarted(id, result) if id == self.id => match result {
                Ok((rates, meters)) => {
                    *self.engine.meters.lock().unwrap() = Some(meters);
                    self.retries = 0;
                    self.state.status = Status::On;
                    self.state.standby = false;
                    self.state.threads = rates.threads;
                    self.state.input_rate = rates.input;
                    self.state.model_rate = rates.model;
                    self.state.output_rate = rates.output;
                    self.publish();
                }
                Err(error) => {
                    self.running(None);
                    self.closed();
                    self.failed(&error);
                }
            },
            // The report without closed devices only says that they take long.
            Message::LiveStopped(id, report) if id == self.id && report.devices_closed => {
                self.running(None);
                if let Some(stop) = self.translate_stop.take() {
                    stop.store(true, Ordering::Release);
                }
                self.closed();
                self.stopped(report);
            }
            _ => {}
        }
    }

    /// The devices are closed: tell who waits for that.
    fn closed(&mut self) {
        if let Some(done) = self.closing.take() {
            *self.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let _ = done.send(());
        }
    }

    fn stopped(&mut self, report: StopReport) {
        if let Some(stats) = report.stats {
            log::info!(
                "Stopped ({:?}): {} frames, {} input and {} output samples dropped, {} underrun",
                report.reason,
                stats.frames_processed,
                stats.input_dropped_samples,
                stats.output_dropped_samples,
                stats.output_underrun_samples
            );
        }
        if self.restart {
            // `follow_demand` opens the next session with the new settings.
            self.restart = false;
            let settings = self.settings();
            if self.model_path(&settings).is_none() {
                return self.missing_model();
            }
            if !self.wanted(&settings) {
                self.preload(&settings);
                self.stand_by();
            }
        } else if report.reason != StopReason::Requested {
            self.failed(reason_text(report.reason));
        } else if self.ready {
            self.stand_by();
        } else {
            self.off();
        }
    }

    /// After a device error, try again while an app needs the microphone: after 2, 4 and 8
    /// seconds, then every 15 seconds.
    fn failed(&mut self, error: &str) {
        self.restart = false;
        self.retries += 1;
        let delay = match self.retries {
            1 => 2,
            2 => 4,
            3 => 8,
            _ => 15,
        };
        self.retry_at = Some(Instant::now() + Duration::from_secs(delay));
        self.state.status = Status::Error;
        self.state.standby = false;
        self.state.message = Some(explain(error));
        self.publish();
    }
}

/// The microphone to open for a choice (`None` follows the system), and a notice when it is not
/// the chosen one. Never Hush's own microphone.
pub fn microphone(choice: Option<&str>) -> eyre::Result<(Selection, Option<String>)> {
    let named = |name: &str| devices::discover(true).and_then(|list| list.named(name));
    let mut notice = None;
    if let Some(name) = choice.filter(|name| !endpoints::is_virtual(name)) {
        if let Ok(selection) = named(name) {
            return Ok((selection, None));
        }
        notice = Some(format!(
            "{name} is not connected. Using the system microphone."
        ));
    }
    let selection = match endpoints::real_microphone() {
        Follow::Default => Selection::Default,
        Follow::Named(name) => named(&name)?,
        Follow::Nothing => return Err(eyre::eyre!("No real microphone is connected")),
    };
    Ok((selection, notice))
}

fn output_selection(settings: &Settings) -> Selection {
    settings
        .output
        .as_ref()
        .and_then(|name| devices::discover(false).and_then(|l| l.named(name)).ok())
        .unwrap_or(Selection::Default)
}

pub fn audio_settings(settings: &Settings, model: PathBuf, virtual_mic: bool) -> AudioSettings {
    let (kind, (rate, layers)) = match settings.engine {
        Model::DeepFilter => (ModelKind::DeepFilter, (hush_core::DEEP_FILTER_RATE, 0)),
        Model::Reuse => (ModelKind::Reuse, settings.quality.model()),
    };
    AudioSettings {
        kind,
        model,
        rate,
        layers,
        look_ahead: 0,
        threads: settings.threads,
        placement: hush_core::WorkerPlacement::Unrestricted,
        scheduling: if cfg!(target_os = "windows") && settings.audio_priority {
            hush_core::WorkerScheduling::WindowsAudio
        } else {
            hush_core::WorkerScheduling::OsDefault
        },
        bypass: false,
        prefill: 1,
        virtual_mic,
        translate: None,
        far_end: None,
        voice: None,
        preloaded: None,
    }
}

/// The voice model for Studio: the chosen engine at full band (`rate`), with a few threads,
/// off the audio path.
pub struct OfflineModel {
    model: Box<dyn hush_core::Enhancer>,
    label: &'static str,
}

impl OfflineModel {
    pub fn process_into(&mut self, input: &[f32], out: &mut Vec<f32>) -> eyre::Result<()> {
        for chunk in input.chunks(self.model.frame()) {
            self.model.process_into(chunk, out)?;
        }
        Ok(())
    }

    /// The samples still owed for the input so far.
    pub fn flush(&mut self) -> eyre::Result<Vec<f32>> {
        self.model.flush()
    }

    pub fn label(&self) -> &'static str {
        self.label
    }
}

pub fn offline_model(app: &AppHandle, rate: u32) -> eyre::Result<OfflineModel> {
    let settings = app.state::<crate::AppState>().settings();
    let data_dir = app.path().app_data_dir()?;
    let path = crate::model::find(&data_dir, settings.engine)
        .ok_or_else(|| eyre::eyre!("Download the voice model first"))?;
    match settings.engine {
        Model::DeepFilter => {
            eyre::ensure!(
                rate == hush_core::DEEP_FILTER_RATE,
                "DeepFilterNet 3 runs at 48 kHz"
            );
            let model = hush_core::DeepFilter::load(&path)?;
            Ok(OfflineModel {
                model: Box::new(model),
                label: "DeepFilterNet 3",
            })
        }
        Model::Reuse => {
            let (_, layers) = crate::settings::Quality::Studio.model();
            let mut model = hush_core::Denoiser::with_config(
                &path,
                hush_core::Config {
                    layers,
                    sample_rate: rate,
                    look_ahead: 0,
                },
            )?;
            let threads = thread::available_parallelism()
                .map_or(2, |n| n.get() / 2)
                .clamp(1, 4);
            model.set_worker_threads_with_options(
                threads,
                hush_core::WorkerPlacement::Unrestricted,
                hush_core::WorkerScheduling::OsDefault,
            )?;
            Ok(OfflineModel {
                model: Box::new(model),
                label: "NVIDIA RE-USE · 48 kHz",
            })
        }
    }
}

/// Reads meters 20 times per second while a window shows them; otherwise sleeps.
fn meter_loop(app: AppHandle, engine: std::sync::Weak<Engine>) {
    let mut last: Option<(u64, Instant)> = None;
    loop {
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let meters = if engine.viewers.load(Ordering::Relaxed) == 0 {
            None
        } else {
            engine.meters.lock().unwrap().clone()
        };
        let Some(meters) = meters else {
            last = None;
            drop(engine);
            thread::sleep(Duration::from_millis(250));
            continue;
        };
        let reading = meters.take();
        let now = Instant::now();
        let load = match last {
            Some((busy, at)) if now > at => {
                (reading.busy_ns.saturating_sub(busy) as f64
                    / now.duration_since(at).as_nanos() as f64) as f32
            }
            _ => 0.0,
        };
        last = Some((reading.busy_ns, now));
        let _ = app.emit(
            "meters",
            Meters {
                input: reading.input_peak.min(1.0),
                output: reading.output_peak.min(1.0),
                load,
                dropped: reading.stats.input_dropped_samples
                    + reading.stats.output_underrun_samples,
            },
        );
        drop(engine);
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_microphone_opens_for_an_app_and_closes_after_it() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut demand = Demand::default();
        assert!(!demand.wants(Some(false), false, at(0)), "no app: closed");
        assert!(demand.wants(Some(true), false, at(1000)));
        // An app that closes the microphone and opens it again does not restart the session.
        assert!(demand.wants(Some(false), false, at(2000)));
        assert!(demand.wants(Some(true), false, at(3000)));
        assert!(demand.wants(Some(false), false, at(6900)));
        assert!(!demand.wants(Some(false), false, at(7000)), "held 4 s");
        assert!(!demand.wants(Some(false), false, at(60_000)));
    }

    #[test]
    fn the_microphone_stays_open_when_asked_or_when_the_system_cannot_tell() {
        let now = Instant::now();
        assert!(Demand::default().wants(None, false, now));
        assert!(Demand::default().wants(Some(false), true, now));
        let mut demand = Demand::default();
        assert!(demand.wants(Some(true), false, now));
        demand.forget();
        assert!(!demand.wants(Some(false), false, now));
    }

    #[test]
    fn the_tray_shows_pass_through_as_off_and_standby_as_on() {
        let mut state = EngineState {
            status: Status::On,
            message: None,
            engine: Model::DeepFilter,
            noise: true,
            standby: true,
            in_use: false,
            threads: 1,
            input_rate: 0,
            model_rate: 0,
            output_rate: 0,
        };
        assert_eq!(state.shown(), Status::On);
        state.noise = false;
        assert_eq!(state.shown(), Status::Off);
        state.status = Status::Error;
        assert_eq!(state.shown(), Status::Error);
    }
}
