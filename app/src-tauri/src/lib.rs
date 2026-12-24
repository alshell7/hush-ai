//! Hush AI desktop app: Tauri commands, windows, tray and start-up.
mod audio;
mod calendar;
mod conversation;
mod engine;
mod insights;
mod listen;
mod mictest;
mod model;
mod notch;
mod recorder;
mod settings;
mod studio;
mod transcribe;
mod translate;
mod tray;
mod vmic;
mod voice_file;
mod windows;

use calendar::{Calendar, CalendarInfo};
use engine::{Engine, EngineState, Status};
use mictest::MicTest;
use recorder::Recorder;
use serde::Serialize;
use settings::{Engine as Model, Settings};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use studio::Studio;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};

/// Launched at login: stay in the tray.
const BACKGROUND_ARG: &str = "--background";

pub struct AppState {
    settings: Mutex<Settings>,
    path: PathBuf,
    data_dir: PathBuf,
    download: Mutex<Option<Arc<AtomicBool>>>,
    viewers: Mutex<HashSet<String>>,
    background: bool,
}

impl AppState {
    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    fn update(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut settings = self.settings.lock().unwrap();
        change(&mut settings);
        if let Err(error) = settings.save(&self.path) {
            log::warn!("Cannot save settings: {error:#}");
        }
        settings.clone()
    }
}

type Reply<T> = Result<T, String>;

fn text(error: eyre::Report) -> String {
    format!("{error:#}")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    settings: Settings,
    models: model::Models,
    engine: EngineState,
    calendar: CalendarInfo,
    platform: &'static str,
    version: &'static str,
}

#[derive(Serialize)]
struct Device {
    /// `None` is the system default.
    name: Option<String>,
    label: String,
}

#[derive(Serialize)]
struct Devices {
    inputs: Vec<Device>,
    outputs: Vec<Device>,
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        windows::show(&window);
        let _ = window.set_focus();
    }
    if let Some(window) = app.get_webview_window("widget") {
        windows::hide(&window);
    }
}

/// Close the main window to the tray. Nothing in it may keep the microphone open.
fn hide_main(app: &AppHandle) {
    app.state::<MicTest>().stop_monitor();
    if let Some(window) = app.get_webview_window("main") {
        windows::hide(&window);
    }
}

/// The shortcut that turns Live Translate on and off during a call.
pub const TRANSLATE_SHORTCUT: &str = "CommandOrControl+Alt+T";

/// Turn one direction of Live Translate on or off. Your voice works with noise cancellation
/// off too: the live session then passes the microphone through unchanged. Their voice comes
/// from the listener. Without an API key it opens Hush at the key setup instead.
pub fn set_translate(app: &AppHandle, side: conversation::Side, on: bool) {
    let translator = app.state::<Arc<translate::Translator>>();
    if on && !translator.info().has_key {
        show_main(app);
        let _ = app.emit("translate-setup", ());
        translator.set_on(app, side, false);
        return;
    }
    translator.set_on(app, side, on);
    if side == conversation::Side::Them {
        app.state::<Arc<listen::Listener>>().refresh();
        return;
    }
    // The live session carries your voice with noise cancellation on or off; start it if it
    // is not running (for example after a device error).
    let engine = app.state::<Arc<Engine>>();
    if on && app.state::<AppState>().settings().onboarded && !engine.is_running() {
        app.state::<MicTest>().stop_monitor();
        engine.start();
    }
}

/// Turn the conversation on or off: the directions the Talk mode names (yours, theirs or both).
pub fn set_talk(app: &AppHandle, on: bool) {
    use conversation::Side;
    let mode = app.state::<AppState>().settings().talk_mode;
    let (me, them) = match mode {
        settings::TalkMode::Me => (on, false),
        settings::TalkMode::Them => (false, on),
        settings::TalkMode::Both => (on, on),
    };
    let translator = app.state::<Arc<translate::Translator>>();
    if translator.is_on(Side::Me) != me {
        set_translate(app, Side::Me, me);
    }
    if translator.is_on(Side::Them) != them {
        set_translate(app, Side::Them, them);
    }
}

/// Whether any direction of the conversation is on.
pub fn talking(app: &AppHandle) -> bool {
    let translator = app.state::<Arc<translate::Translator>>();
    translator.is_on(conversation::Side::Me) || translator.is_on(conversation::Side::Them)
}

/// Turn noise cancellation on or off, and remember it. Off does not silence Hush AI
/// Microphone: the session restarts as a pass-through, so apps keep hearing your voice as it
/// is and nobody has to change microphones. Only quitting Hush silences it.
pub fn set_enabled(app: &AppHandle, on: bool) {
    let settings = app.state::<AppState>().update(|s| s.enabled = on);
    let _ = app.emit("settings", &settings);
    let engine = app.state::<Arc<Engine>>();
    if settings.onboarded {
        app.state::<MicTest>().stop_monitor();
        engine.start();
    } else {
        engine.stop();
    }
}

#[tauri::command]
fn snapshot(app: AppHandle, state: tauri::State<AppState>) -> Snapshot {
    Snapshot {
        settings: state.settings(),
        models: model::all(&state.data_dir),
        engine: app.state::<Arc<Engine>>().state(),
        calendar: app.state::<Arc<Calendar>>().info(),
        platform: std::env::consts::OS,
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// The frontend has drawn its first frame: show the main window without a white flash.
#[tauri::command]
fn app_ready(app: AppHandle, state: tauri::State<AppState>) {
    if !state.background || !state.settings().onboarded {
        show_main(&app);
    } else if let Some(window) = app.get_webview_window("main") {
        windows::rest(&window);
    }
}

#[tauri::command]
async fn devices() -> Reply<Devices> {
    tauri::async_runtime::spawn_blocking(|| {
        let list = |input: bool| -> eyre::Result<Vec<Device>> {
            // Names only: the windows ask every few seconds.
            let mut names = audio::endpoints::names(input);
            let mut seen = HashSet::new();
            names.retain(|name| seen.insert(name.clone()));
            let mut devices: Vec<Device> = names
                .into_iter()
                // Never offer Hush's own devices as a microphone or headphones.
                .filter(|name| !audio::endpoints::is_virtual(name))
                .map(|name| Device {
                    name: Some(name.clone()),
                    label: name,
                })
                .collect();
            devices.insert(
                0,
                Device {
                    name: None,
                    label: "System default".into(),
                },
            );
            Ok(devices)
        };
        Ok(Devices {
            inputs: list(true).map_err(text)?,
            outputs: list(false).map_err(text)?,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn update_settings(app: AppHandle, patch: serde_json::Value) -> Reply<Settings> {
    let state = app.state::<AppState>();
    let before = state.settings();
    let mut merged = serde_json::to_value(&before).map_err(|e| e.to_string())?;
    if let (Some(target), Some(source)) = (merged.as_object_mut(), patch.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let next: Settings = serde_json::from_value(merged).map_err(|e| e.to_string())?;
    let saved = state.update(|s| *s = next.clone());
    let _ = app.emit("settings", &saved);
    let restart = before.input != saved.input
        || before.echo != saved.echo
        || before.engine != saved.engine
        || before.quality != saved.quality
        || before.threads != saved.threads
        || before.audio_priority != saved.audio_priority;
    if before.listen != saved.listen
        || before.listen_clean != saved.listen_clean
        || before.listen_voice != saved.listen_voice
        || before.listen_output != saved.listen_output
        || before.on_demand != saved.on_demand
    {
        app.state::<Arc<listen::Listener>>().refresh();
    }
    app.state::<Arc<listen::Listener>>()
        .set_volume(saved.listen_volume);
    if before.overlay != saved.overlay
        || before.hide_from_capture != saved.hide_from_capture
        || before.onboarded != saved.onboarded
    {
        notch::apply(&app);
        if saved.overlay == settings::Overlay::Notch {
            if let Some(widget) = app.get_webview_window("widget") {
                windows::hide(&widget);
            }
        }
    }
    if before.calendar_sync != saved.calendar_sync {
        app.state::<Arc<Calendar>>().refresh();
    }
    if before.enabled != saved.enabled {
        set_enabled(&app, saved.enabled);
    } else if restart && saved.onboarded {
        // Also when the microphone is closed: the new model loads before the next call.
        app.state::<Arc<Engine>>().start();
    }
    Ok(saved)
}

#[tauri::command]
fn set_enabled_command(app: AppHandle, on: bool) {
    set_enabled(&app, on);
}

/// A window starts or stops showing meters.
#[tauri::command]
fn watch_meters(
    window: tauri::Window,
    state: tauri::State<AppState>,
    engine: tauri::State<Arc<Engine>>,
    on: bool,
) {
    let mut viewers = state.viewers.lock().unwrap();
    if on {
        viewers.insert(window.label().to_string());
    } else {
        viewers.remove(window.label());
    }
    engine.viewers.store(viewers.len(), Ordering::Relaxed);
}

#[tauri::command]
async fn model_download(app: AppHandle, engine: Model) -> Reply<model::Models> {
    let state = app.state::<AppState>();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        // One download at a time: a second one would race on the same file.
        let mut slot = state.download.lock().unwrap();
        if slot.is_some() {
            return Err("The voice model is already downloading".into());
        }
        *slot = Some(cancel.clone());
    }
    let data_dir = state.data_dir.clone();
    let events = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        model::download(&data_dir, engine, &cancel, |progress| {
            let _ = events.emit("model-progress", progress);
        })
    })
    .await;
    *state.download.lock().unwrap() = None;
    result.map_err(|e| e.to_string())?.map_err(text)?;
    let models = model::all(&state.data_dir);
    let _ = app.emit("models", &models);
    // Noise cancellation was waiting for this model.
    let engine_state = app.state::<Arc<Engine>>();
    let settings = state.settings();
    if settings.enabled
        && settings.onboarded
        && settings.engine == engine
        && engine_state.state().status == Status::Error
        && !engine_state.is_running()
    {
        engine_state.start();
    }
    Ok(models)
}

#[tauri::command]
fn model_cancel(state: tauri::State<AppState>) {
    if let Some(cancel) = state.download.lock().unwrap().as_ref() {
        cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn model_remove(app: AppHandle, engine: Model) -> Reply<model::Models> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let live = app.state::<Arc<Engine>>();
        let settings = state.settings();
        if settings.engine == engine {
            // A loaded model keeps its file open.
            live.close(std::time::Duration::from_secs(3));
        }
        let removed = model::remove(&state.data_dir, engine).map_err(text);
        if settings.engine == engine && settings.onboarded {
            // Pass-through goes on without a model; noise cancellation asks for it.
            live.start();
        }
        removed?;
        let models = model::all(&state.data_dir);
        let _ = app.emit("models", &models);
        Ok(models)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn vmic_status(app: AppHandle) -> Reply<vmic::Info> {
    let running = app.state::<Arc<Engine>>().is_running();
    tauri::async_runtime::spawn_blocking(move || vmic::status(running))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn vmic_install(app: AppHandle) -> Reply<vmic::Info> {
    let resources = app.path().resource_dir().unwrap_or_default();
    let engine = app.state::<Arc<Engine>>().inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        vmic::install(&resources)?;
        Ok::<_, eyre::Report>(vmic::status(engine.is_running()))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(text)?;
    // A new microphone may need a fresh session.
    if result.state == vmic::State::Ready && app.state::<AppState>().settings().onboarded {
        app.state::<Arc<Engine>>().start();
        app.state::<Arc<listen::Listener>>().refresh();
    }
    Ok(result)
}

#[tauri::command]
async fn vmic_uninstall(app: AppHandle) -> Reply<vmic::Info> {
    let engine = app.state::<Arc<Engine>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.close(std::time::Duration::from_secs(3));
        vmic::uninstall()?;
        Ok::<_, eyre::Report>(vmic::status(false))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(text)
}

#[tauri::command]
fn mic_monitor(app: AppHandle, on: bool) -> Reply<()> {
    let test = app.state::<MicTest>();
    if on && !app.state::<Arc<Engine>>().is_running() {
        let input = app.state::<AppState>().settings().input;
        test.start_monitor(&app, input).map_err(text)
    } else {
        test.stop_monitor();
        Ok(())
    }
}

#[tauri::command]
fn test_record(app: AppHandle, seconds: f32) -> Reply<()> {
    app.state::<MicTest>()
        .record(&app, seconds.clamp(1.0, 15.0))
        .map_err(text)
}

#[tauri::command]
fn test_play(app: AppHandle, enhanced: bool) -> Reply<()> {
    app.state::<MicTest>().play(&app, enhanced).map_err(text)
}

#[tauri::command]
fn test_stop(test: tauri::State<MicTest>) {
    test.stop();
}

/// Studio: enhance a file the user dropped or chose.
#[tauri::command]
fn studio_open(app: AppHandle, path: String) {
    app.state::<Studio>().open(&app, PathBuf::from(path), None);
}

/// Studio: record from the microphone; `studio_stop` ends the recording and enhances it.
#[tauri::command]
fn studio_record(app: AppHandle, input: Option<String>) -> Reply<()> {
    app.state::<Studio>().record(&app, input).map_err(text)
}

/// The level of a microphone before a Studio recording ("mic-level" events). Works while
/// noise cancellation runs: both read the microphone in shared mode.
#[tauri::command]
fn studio_monitor(app: AppHandle, on: bool, input: Option<String>) -> Reply<()> {
    let test = app.state::<MicTest>();
    if on {
        test.start_monitor(&app, input).map_err(text)
    } else {
        test.stop_monitor();
        Ok(())
    }
}

#[tauri::command]
fn studio_stop(studio: tauri::State<Studio>) {
    studio.stop_recording();
}

#[tauri::command]
fn studio_cancel(app: AppHandle) {
    app.state::<Studio>().cancel(&app);
}

#[tauri::command]
async fn studio_save(app: AppHandle, path: String) -> Reply<()> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Studio>().save(std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(text)
}

#[tauri::command]
fn calendar_info(calendar: tauri::State<Arc<Calendar>>) -> CalendarInfo {
    calendar.info()
}

#[tauri::command]
async fn calendar_connect(app: AppHandle, address: String) -> Reply<CalendarInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Arc<Calendar>>().connect(&app, &address)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// What an address holds, without keeping it.
#[tauri::command]
async fn calendar_check(app: AppHandle, address: String) -> Reply<calendar::Preview> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Arc<Calendar>>().check(&address))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Open Google Calendar's settings, where the secret address is.
#[tauri::command]
fn calendar_open_settings(app: AppHandle) -> Reply<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(
            "https://calendar.google.com/calendar/u/0/r/settings",
            None::<&str>,
        )
        .map_err(|e| e.to_string())
}

/// Forget one calendar (`id`), or all of them.
#[tauri::command]
fn calendar_disconnect(app: AppHandle, id: Option<String>) -> CalendarInfo {
    app.state::<Arc<Calendar>>().disconnect(&app, id.as_deref())
}

/// Follow or pause one calendar.
#[tauri::command]
fn calendar_set_enabled(app: AppHandle, id: String, enabled: bool) -> CalendarInfo {
    app.state::<Arc<Calendar>>().set_enabled(&app, &id, enabled)
}

#[tauri::command]
fn calendar_refresh(calendar: tauri::State<Arc<Calendar>>) {
    calendar.refresh();
}

/// Open a meeting's call link. Only links read from the calendar can be opened.
#[tauri::command]
fn calendar_join(app: AppHandle, id: String) -> Reply<()> {
    use tauri_plugin_opener::OpenerExt;
    let link = app
        .state::<Arc<Calendar>>()
        .link(&id)
        .ok_or("This meeting has no call link")?;
    app.opener()
        .open_url(link, None::<&str>)
        .map_err(|e| e.to_string())
}

/// The widget's content changed height.
#[tauri::command]
fn widget_fit(app: AppHandle, height: f64) {
    tray::fit_widget(&app, height);
}

#[tauri::command]
fn open_main(app: AppHandle) {
    show_main(&app);
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

/// `HUSH_SELFTEST=1`: the frontend drives an end-to-end check and reports here.
#[tauri::command]
fn selftest_mode() -> bool {
    std::env::var_os("HUSH_SELFTEST").is_some()
}

#[tauri::command]
fn translate_info(
    translator: tauri::State<Arc<translate::Translator>>,
) -> translate::TranslateInfo {
    translator.info()
}

/// The languages Live Translate speaks, as BCP-47 codes.
#[tauri::command]
fn translate_languages() -> Vec<&'static str> {
    translate::LANGUAGES.to_vec()
}

/// The Gemini models Hush knows for live translation.
#[tauri::command]
fn translate_models() -> &'static [translate::Model] {
    translate::MODELS
}

/// Translate with this Gemini model from now on. Checked with Google first, so a typing error
/// shows here and not in the next call.
#[tauri::command]
async fn translate_set_model(app: AppHandle, model: String) -> Reply<Settings> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = app
            .state::<Arc<translate::Translator>>()
            .check_model(&app, &model)
            .map_err(|e| e.to_string())?;
        let saved = app
            .state::<AppState>()
            .update(|s| s.translate_model.clone_from(&id));
        let _ = app.emit("settings", &saved);
        Ok(saved)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Check a Gemini API key with a short session with Google, then keep it.
#[tauri::command]
async fn translate_set_key(app: AppHandle, key: String) -> Reply<translate::TranslateInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Arc<translate::Translator>>()
            .set_key(&app, &key)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Every conversation, newest first, without its lines.
#[tauri::command]
fn conversations_list(
    conversations: tauri::State<conversation::Conversations>,
) -> Vec<conversation::Summary> {
    conversations.list()
}

#[tauri::command]
fn conversation_get(
    conversations: tauri::State<conversation::Conversations>,
    id: i64,
) -> Option<conversation::Thread> {
    conversations.get(id)
}

#[tauri::command]
fn conversation_star(
    conversations: tauri::State<conversation::Conversations>,
    id: i64,
    starred: bool,
) -> Option<conversation::Summary> {
    conversations.star(id, starred)
}

#[tauri::command]
fn conversation_rename(
    conversations: tauri::State<conversation::Conversations>,
    id: i64,
    title: Option<String>,
) -> Option<conversation::Summary> {
    conversations.rename(id, title)
}

#[tauri::command]
fn conversation_delete(conversations: tauri::State<conversation::Conversations>, id: i64) {
    conversations.delete(id);
}

#[tauri::command]
fn conversations_clear(conversations: tauri::State<conversation::Conversations>) {
    conversations.clear();
}

/// Write conversations (all when `ids` is empty) as "md", "txt" or "json".
#[tauri::command]
fn conversations_export(
    conversations: tauri::State<conversation::Conversations>,
    ids: Vec<i64>,
    format: String,
    path: String,
) -> Reply<()> {
    conversations
        .export(&ids, &format, std::path::Path::new(&path))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn listen_info(listener: tauri::State<Arc<listen::Listener>>) -> listen::ListenInfo {
    listener.info()
}

/// Windows: whether Hush AI Speaker is "ready", a second cable is "installed" (to be named),
/// or it is "missing". Elsewhere Hush AI Speaker comes with Hush: always "ready".
#[tauri::command]
async fn speaker_status() -> &'static str {
    // Off the main thread: it asks the system for its devices.
    tauri::async_runtime::spawn_blocking(find_speaker)
        .await
        .unwrap_or("missing")
}

fn find_speaker() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        use audio::live_io::vb_cable::{speaker_status, Status};
        match speaker_status() {
            Status::Ready => "ready",
            Status::Installed => "installed",
            Status::Missing => "missing",
        }
    }
    #[cfg(not(target_os = "windows"))]
    "ready"
}

/// Windows: name the second cable Hush AI Speaker (one administrator prompt).
#[tauri::command]
async fn speaker_setup(app: AppHandle) -> Reply<&'static str> {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(audio::live_io::vb_cable::setup_speaker)
            .await
            .map_err(|e| e.to_string())?
            .map_err(text)?;
    }
    app.state::<Arc<listen::Listener>>().refresh();
    Ok(speaker_status().await)
}

/// Their voice's level, 0..1.
#[tauri::command]
fn listen_level(listener: tauri::State<Arc<listen::Listener>>) -> f32 {
    f32::from_bits(listener.level.load(std::sync::atomic::Ordering::Relaxed))
}

#[tauri::command]
fn translate_remove_key(app: AppHandle) -> translate::TranslateInfo {
    app.state::<Arc<translate::Translator>>().remove_key(&app)
}

/// Your voice's direction (the self-test and older windows).
#[tauri::command]
fn translate_set(app: AppHandle, on: bool) -> translate::TranslateInfo {
    set_translate(&app, conversation::Side::Me, on);
    app.state::<Arc<translate::Translator>>().info()
}

#[tauri::command]
fn translate_set_side(
    app: AppHandle,
    side: conversation::Side,
    on: bool,
) -> translate::TranslateInfo {
    set_translate(&app, side, on);
    app.state::<Arc<translate::Translator>>().info()
}

#[tauri::command]
fn talk_set(app: AppHandle, on: bool) -> translate::TranslateInfo {
    set_talk(&app, on);
    app.state::<Arc<translate::Translator>>().info()
}

/// Open Google AI Studio's API key page.
#[tauri::command]
fn translate_open_keys(app: AppHandle) -> Reply<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url("https://aistudio.google.com/apikey", None::<&str>)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- Recordings

type Records<'a> = tauri::State<'a, Arc<Recorder>>;

/// From the tray: record, or stop. The first time Hush opens, to say what recording means.
fn toggle_recording(app: &AppHandle) {
    let recorder = app.state::<Arc<Recorder>>();
    tray::update_recording(app, recorder.is_on());
    if recorder.is_on() {
        recorder.stop();
    } else if app.state::<AppState>().settings().record_notice {
        recorder.start();
    } else {
        show_main(app);
        let _ = app.emit("record-ask", ());
    }
}

/// Run slow work (disk, network) off the main thread.
async fn apart<T: Send + 'static>(
    recorder: Records<'_>,
    work: impl FnOnce(&Recorder) -> eyre::Result<T> + Send + 'static,
) -> Reply<T> {
    let recorder = recorder.inner().clone();
    tauri::async_runtime::spawn_blocking(move || work(&recorder))
        .await
        .map_err(|e| e.to_string())?
        .map_err(text)
}

#[tauri::command]
fn recorder_info(recorder: Records) -> recorder::RecorderInfo {
    recorder.info()
}

#[tauri::command]
fn recording_toggle(app: AppHandle) {
    toggle_recording(&app);
}

#[tauri::command]
fn recording_start(recorder: Records) {
    recorder.start();
}

#[tauri::command]
fn recording_stop(recorder: Records) {
    recorder.stop();
}

#[tauri::command]
async fn recordings_list(recorder: Records<'_>) -> Reply<Vec<recorder::Recording>> {
    apart(recorder, |r| Ok(r.list())).await
}

#[tauri::command]
async fn recording_get(recorder: Records<'_>, id: i64) -> Reply<recorder::Detail> {
    apart(recorder, move |r| r.get(id)).await
}

#[tauri::command]
async fn recording_rename(
    app: AppHandle,
    recorder: Records<'_>,
    id: i64,
    title: String,
) -> Reply<()> {
    apart(recorder, move |r| r.rename(&app, id, &title)).await
}

#[tauri::command]
async fn recording_star(app: AppHandle, recorder: Records<'_>, id: i64, on: bool) -> Reply<()> {
    apart(recorder, move |r| r.star(&app, id, on)).await
}

#[tauri::command]
async fn recording_delete(app: AppHandle, recorder: Records<'_>, id: i64) -> Reply<()> {
    apart(recorder, move |r| r.delete(&app, id)).await
}

/// The audio file for the player.
#[tauri::command]
async fn recording_audio(recorder: Records<'_>, id: i64) -> Reply<String> {
    apart(recorder, move |r| Ok(r.playable(id)?.display().to_string())).await
}

#[tauri::command]
fn recording_transcribe(app: AppHandle, recorder: Records, id: i64) {
    recorder.process(&app, id, recorder::Task::Transcript);
}

/// Run one prompt; without one, the prompt chosen for its meeting.
#[tauri::command]
fn recording_insight(app: AppHandle, recorder: Records, id: i64, prompt: Option<String>) {
    let task = prompt.map_or(recorder::Task::Everything, recorder::Task::Insight);
    recorder.process(&app, id, task);
}

#[tauri::command]
async fn recording_insight_delete(
    app: AppHandle,
    recorder: Records<'_>,
    id: i64,
    insight: i64,
) -> Reply<()> {
    apart(recorder, move |r| r.delete_insight(&app, id, insight)).await
}

/// Save the insights and the transcript as Markdown, or the audio.
#[tauri::command]
async fn recording_export(recorder: Records<'_>, id: i64, path: String, audio: bool) -> Reply<()> {
    apart(recorder, move |r| {
        if audio {
            std::fs::copy(r.audio(id), path)?;
        } else {
            std::fs::write(path, r.markdown(id)?)?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
fn insight_presets() -> &'static [insights::Preset] {
    insights::PRESETS
}

/// The last characters of the OpenAI key, when there is one.
#[tauri::command]
fn openai_hint(recorder: Records) -> Option<String> {
    recorder.openai_hint()
}

#[tauri::command]
async fn openai_set_key(app: AppHandle, recorder: Records<'_>, key: String) -> Reply<()> {
    apart(recorder, move |r| r.set_openai_key(&key)).await?;
    let hint = app.state::<Arc<Recorder>>().openai_hint();
    let _ = app.emit("openai", hint);
    Ok(())
}

#[tauri::command]
fn openai_remove_key(app: AppHandle, recorder: Records) {
    recorder.remove_openai_key();
    let _ = app.emit("openai", None::<String>);
}

/// Open the page where a service gives out API keys.
#[tauri::command]
fn service_open_keys(app: AppHandle, service: transcribe::Service) -> Reply<()> {
    use tauri_plugin_opener::OpenerExt;
    let page = match service {
        transcribe::Service::Google => "https://aistudio.google.com/apikey",
        transcribe::Service::OpenAi => "https://platform.openai.com/api-keys",
    };
    app.opener()
        .open_url(page, None::<&str>)
        .map_err(|e| e.to_string())
}

/// Self-test inputs: a noisy WAV for Studio, where to save its result, the calendar address
/// from `HUSH_TEST_ICAL` and a Gemini key from `HUSH_TEST_GEMINI_KEY`. Only in self-test mode.
#[tauri::command]
fn selftest_fixture(app: AppHandle, kind: String) -> Reply<Option<String>> {
    if std::env::var_os("HUSH_SELFTEST").is_none() {
        return Err("Only in self-test mode".into());
    }
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    match kind.as_str() {
        "studio" => {
            // 4 s of 44.1 kHz stereo: a voice-like tone that comes and goes, over noise.
            let path = dir.join("selftest-input.wav");
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::create(&path, spec).map_err(|e| e.to_string())?;
            let mut seed = 0x2545_f491_u32;
            for i in 0..44_100 * 4 {
                let t = i as f32 / 44_100.0;
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let noise = (seed as f32 / u32::MAX as f32 - 0.5) * 0.2;
                let voice = (t * 2.0 * std::f32::consts::PI * 180.0).sin()
                    * (t * std::f32::consts::PI * 2.0).sin().max(0.0)
                    * 0.4;
                let sample = ((voice + noise) * i16::MAX as f32) as i16;
                writer.write_sample(sample).map_err(|e| e.to_string())?;
                writer.write_sample(sample).map_err(|e| e.to_string())?;
            }
            writer.finalize().map_err(|e| e.to_string())?;
            Ok(Some(path.display().to_string()))
        }
        "save" => Ok(Some(dir.join("selftest-clean.wav").display().to_string())),
        "ical" => Ok(std::env::var("HUSH_TEST_ICAL")
            .ok()
            .filter(|v| !v.is_empty())),
        "gemini" => Ok(std::env::var("HUSH_TEST_GEMINI_KEY")
            .ok()
            .filter(|v| !v.is_empty())),
        _ => Err(format!("Unknown fixture {kind}")),
    }
}

#[tauri::command]
fn selftest_report(app: AppHandle, line: String) {
    println!("[selftest] {line}");
    if line == "DONE" {
        app.exit(0);
    }
}

/// macOS: Hush's microphone and speaker carry sound only while Hush runs. When Hush quits, the
/// system goes back to real devices, so the next call works without Hush; when Hush starts, its
/// devices are the system's again.
#[cfg(target_os = "macos")]
mod defaults {
    use super::*;
    use audio::endpoints;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// Set before Hush gives the defaults back. From then on they are not Hush's, and
    /// [`restore`] must not take that for the user's choice while the app finishes.
    static LEAVING: AtomicBool = AtomicBool::new(false);

    fn remember(app: &AppHandle, microphone: bool, speaker: bool) {
        let state = app.state::<AppState>();
        let settings = state.settings();
        if (settings.adopt_microphone, settings.adopt_speaker) != (microphone, speaker) {
            state.update(|s| {
                s.adopt_microphone = microphone;
                s.adopt_speaker = speaker;
            });
        }
    }

    pub fn release(app: &AppHandle) {
        LEAVING.store(true, Ordering::SeqCst);
        let settings = app.state::<AppState>().settings();
        let (microphone, speaker) = endpoints::release_defaults(
            settings.input.as_deref(),
            settings.listen_output.as_deref(),
        );
        remember(app, microphone, speaker);
    }

    /// Make Hush's devices the system's again if they were, then keep in mind whether they
    /// are: after a crash nobody calls [`release`].
    pub fn restore(app: &AppHandle) {
        let app = app.clone();
        let _ = std::thread::Builder::new()
            .name("hush-defaults".into())
            .spawn(move || {
                let settings = app.state::<AppState>().settings();
                let mut left = (settings.adopt_microphone, settings.adopt_speaker);
                // The plug-in shows its devices a moment after it sees Hush.
                for _ in 0..30 {
                    left = endpoints::adopt_defaults(left.0, left.1);
                    if left == (false, false) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                let own = |input| {
                    endpoints::default_name(input).is_some_and(|name| name.starts_with("Hush AI"))
                };
                loop {
                    let (microphone, speaker) = (own(true), own(false));
                    // Looked at after the defaults: `release` sets it before it changes them.
                    if LEAVING.load(Ordering::SeqCst) {
                        return;
                    }
                    remember(&app, microphone, speaker);
                    std::thread::sleep(Duration::from_secs(20));
                }
            });
    }
}

/// Tells the Mac's Hush devices that Hush runs: they show only then, so a call falls back to the
/// real microphone and speakers when Hush is closed.
#[cfg(target_os = "macos")]
mod presence {
    use hush_core::virtual_mic::VirtualMic;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    static QUIT: AtomicBool = AtomicBool::new(false);

    /// A thread of its own: opening a microphone can wait for the user's permission.
    pub fn start() {
        let _ = std::thread::Builder::new()
            .name("hush-presence".into())
            .spawn(|| {
                let mut plug_in = None;
                while !QUIT.load(Ordering::Acquire) {
                    // Installed later, or updated.
                    if plug_in.is_none() {
                        plug_in = VirtualMic::open_observer().ok();
                    }
                    if let Some(plug_in) = &plug_in {
                        plug_in.beat(true);
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
    }

    pub fn quit() {
        QUIT.store(true, Ordering::Release);
        if let Ok(plug_in) = VirtualMic::open_observer() {
            plug_in.beat(false);
        }
    }
}

pub fn run() {
    // The administrator helper that renames VB-CABLE (started by Hush itself through UAC).
    #[cfg(target_os = "windows")]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(index) = args.iter().position(|a| a == "--vb-cable") {
            let action = args.get(index + 1).map_or("setup", String::as_str);
            std::process::exit(audio::live_io::vb_cable::elevated_main(action));
        }
    }
    let background = std::env::args().any(|a| a == BACKGROUND_ARG);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    use tauri_plugin_global_shortcut::ShortcutState;
                    if event.state() == ShortcutState::Pressed {
                        let on = talking(app);
                        set_talk(app, !on);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![BACKGROUND_ARG]),
        ))
        .setup(move |app| {
            let handle = app.handle();
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            let path = config_dir.join("settings.json");
            let settings = Settings::load(&path);
            // Hush AI Microphone works from the start, with noise cancellation on or off.
            let start = settings.onboarded;
            app.manage(AppState {
                settings: Mutex::new(settings),
                path,
                data_dir,
                download: Mutex::new(None),
                viewers: Mutex::new(HashSet::new()),
                background,
            });
            app.manage(audio::bus::Buses::default());
            app.manage(MicTest::default());
            app.manage(Studio::default());
            Studio::startup(handle);
            app.manage(Calendar::new(handle));
            app.manage(Arc::new(translate::Translator::new(handle)));
            app.manage(conversation::Conversations::new(handle));
            app.manage(Arc::new(listen::Listener::new()));
            {
                let app = handle.clone();
                std::thread::Builder::new()
                    .name("hush-listen".into())
                    .spawn(move || listen::run(app))?;
                #[cfg(not(target_os = "macos"))]
                {
                    let app = handle.clone();
                    std::thread::Builder::new()
                        .name("hush-speakers".into())
                        .spawn(move || audio::loopback::run(app))?;
                }
            }
            {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                // Another app may own the combination already; Hush works without it.
                if let Err(error) = handle.global_shortcut().register(TRANSLATE_SHORTCUT) {
                    log::warn!("Cannot register {TRANSLATE_SHORTCUT}: {error}");
                }
            }
            let engine = Engine::new(handle.clone());
            app.manage(engine.clone());
            app.manage(Recorder::new(handle)?);
            tray::create(handle)?;
            tray::follow_theme(handle);
            notch::setup(handle)?;
            notch::apply(handle);
            if let Some(widget) = app.get_webview_window("widget") {
                windows::rest(&widget);
            }
            #[cfg(target_os = "macos")]
            {
                presence::start();
                defaults::restore(handle);
            }
            if start {
                engine.start();
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                api.prevent_close();
                let app = window.app_handle();
                hide_main(app);
                let state = app.state::<AppState>();
                if !state.settings().tray_hint_shown {
                    state.update(|s| s.tray_hint_shown = true);
                    let _ = app.emit("tray-hint", ());
                    tray::show_hint(app);
                }
            }
            WindowEvent::Focused(false) if window.label() == "widget" => {
                tray::widget_blurred(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            app_ready,
            devices,
            update_settings,
            set_enabled_command,
            watch_meters,
            model_download,
            model_cancel,
            model_remove,
            vmic_status,
            vmic_install,
            vmic_uninstall,
            mic_monitor,
            test_record,
            test_play,
            test_stop,
            studio_open,
            studio_record,
            studio_monitor,
            studio_stop,
            studio_cancel,
            studio_save,
            translate_info,
            translate_languages,
            translate_models,
            translate_set_model,
            translate_set_key,
            translate_remove_key,
            conversations_list,
            conversation_get,
            conversation_star,
            conversation_rename,
            conversation_delete,
            conversations_clear,
            conversations_export,
            listen_info,
            listen_level,
            speaker_status,
            speaker_setup,
            notch::notch_region,
            notch::notch_geometry,
            translate_set,
            translate_set_side,
            talk_set,
            translate_open_keys,
            calendar_info,
            calendar_check,
            calendar_connect,
            calendar_open_settings,
            calendar_disconnect,
            calendar_set_enabled,
            calendar_refresh,
            calendar_join,
            open_main,
            widget_fit,
            quit,
            recorder_info,
            recording_toggle,
            recording_start,
            recording_stop,
            recordings_list,
            recording_get,
            recording_rename,
            recording_star,
            recording_delete,
            recording_audio,
            recording_transcribe,
            recording_insight,
            recording_insight_delete,
            recording_export,
            insight_presets,
            openai_hint,
            openai_set_key,
            openai_remove_key,
            service_open_keys,
            selftest_mode,
            selftest_fixture,
            selftest_report,
        ])
        .build(tauri::generate_context!())
        .expect("Hush AI could not start")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show_main(app),
            RunEvent::Exit => {
                #[cfg(target_os = "macos")]
                {
                    defaults::release(app);
                    presence::quit();
                }
                app.state::<Arc<Recorder>>()
                    .close(std::time::Duration::from_secs(2));
                app.state::<Arc<Engine>>()
                    .close(std::time::Duration::from_millis(700));
                app.state::<conversation::Conversations>().flush(true);
                #[cfg(target_os = "linux")]
                audio::pulse::remove();
            }
            _ => {}
        });
}
