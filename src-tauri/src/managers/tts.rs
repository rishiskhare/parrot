use crate::model_families::{
    self, choose_voice, primary_language, ClonedVoice, LoadContext, SpeechEngine, Voice,
};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait};
use log::{debug, error, info};
use rodio::{DeviceSinkBuilder, MixerDeviceSink};
use serde::Serialize;
use std::cell::Cell;
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};

use crate::managers::history::HistoryManager;
use crate::managers::model::ModelManager;
use crate::managers::playback::{join_text, Chunk, Playback, SentenceSkip};
use crate::managers::voices::VoiceManager;
use crate::overlay::{
    hide_speaking_overlay, show_overlay_caption, show_processing_overlay, show_speaking_overlay,
    OverlayCaption,
};
use crate::settings::{get_settings, ModelUnloadTimeout};
use crate::text_normalization::normalize_text_for_tts;

const ENGINE_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Clone, Debug, Serialize)]
struct ModelStateEvent {
    event_type: String,
    error: Option<String>,
}

/// Tells the frontend the model started loading, loaded, failed or unloaded.
fn emit_model_state(app: &AppHandle, event_type: &str, error: Option<String>) {
    let _ = app.emit(
        "model-state-changed",
        ModelStateEvent {
            event_type: event_type.to_string(),
            error,
        },
    );
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TtsLifecycleState {
    Idle = 0,
    Processing = 1,
    Speaking = 2,
    Paused = 3,
}

pub struct TTSManager {
    engine: SharedEngineSlot,
    app_handle: AppHandle,
    model_manager: Arc<ModelManager>,
    voice_manager: Arc<VoiceManager>,
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
    generation: Arc<AtomicU64>,
    active_request: Arc<AtomicU64>,
    lifecycle_state: Arc<AtomicU8>,
    current_read: Arc<Mutex<Option<CurrentRead>>>,
    /// The thread of the latest voice preview.
    voice_preview: Mutex<Option<JoinHandle<()>>>,
    /// How many calls are reading the voice list, which needs the loaded model.
    voice_list_requests: AtomicUsize,
    last_activity: Arc<AtomicU64>,
    shutdown_signal: Arc<AtomicBool>,
    espeak_ng_path: Option<PathBuf>,
    espeak_ng_data_path: Option<PathBuf>,
}

/// What a request speaks.
#[derive(Debug, Clone, PartialEq)]
enum Speech {
    /// The user's text. It shows in the overlay and is saved to history.
    Text {
        text: String,
        /// Where to continue, if the read was restarted.
        resume: Option<Resume>,
    },
    /// A phrase that shows how a voice sounds: this one, which isn't saved yet,
    /// or else the selected one.
    VoicePreview(Option<Arc<ClonedVoice>>),
}

/// A text that is already split, and the index of the chunk to start from. The
/// chunks before it stay, so the user can still go back to them.
#[derive(Debug, Clone, PartialEq)]
struct Resume {
    chunks: Vec<Chunk>,
    start: usize,
}

impl Resume {
    /// Splits the text from `start` again, so its first chunk is short and
    /// playback starts soon.
    fn split_again(self, lang: &str, min_chars: usize) -> Self {
        let Self { mut chunks, start } = self;
        let rest = chunks.split_off(start);
        let starts_sentence = rest.first().is_some_and(|chunk| chunk.starts_sentence);
        let mut rest = sentences(&join_text(rest.iter()), lang);
        if let Some(first) = rest.first_mut() {
            first.starts_sentence = starts_sentence;
        }
        chunks.append(&mut split_sentences(rest, lang, min_chars));
        Self { chunks, start }
    }
}

/// The speech in progress.
struct CurrentRead {
    request_id: u64,
    speech: Speech,
    /// `None` until the text is split.
    playback: Option<Arc<Playback>>,
}

impl CurrentRead {
    /// Speech that continues a read from the sentence playing now. `None` for a
    /// voice preview, which isn't worth continuing.
    fn rest(&self) -> Option<Speech> {
        let Speech::Text { text, resume } = &self.speech else {
            return None;
        };
        let resume = match &self.playback {
            Some(playback) => Some(Resume {
                chunks: playback.chunks().to_vec(),
                start: playback.position().chunk,
            }),
            None => resume.clone(),
        };
        Some(Speech::Text {
            text: text.clone(),
            resume,
        })
    }
}

/// Held while a model loads. Dropping it clears the loading flag and wakes the
/// requests waiting for the load, also when the loading thread panics.
struct LoadingGuard {
    is_loading: Arc<Mutex<bool>>,
    condvar: Arc<Condvar>,
    /// The flag is already cleared, and may belong to a newer load.
    finished: bool,
}

impl LoadingGuard {
    /// Starts a load, unless one is running or `is_current` finds that the
    /// selected model is already loaded.
    fn start(
        is_loading: &Arc<Mutex<bool>>,
        condvar: &Arc<Condvar>,
        is_current: impl FnOnce() -> bool,
    ) -> Option<Self> {
        let mut loading = lock_loading(is_loading);
        if *loading || is_current() {
            return None;
        }
        *loading = true;
        Some(Self {
            is_loading: Arc::clone(is_loading),
            condvar: Arc::clone(condvar),
            finished: false,
        })
    }

    /// Ends the load if `install` returns a result, in one step: `start` can't
    /// run between `install` and clearing the flag.
    fn finish_with<R>(&mut self, install: impl FnOnce() -> Option<R>) -> Option<R> {
        let mut loading = lock_loading(&self.is_loading);
        let installed = install()?;
        *loading = false;
        self.finished = true;
        self.condvar.notify_all();
        Some(installed)
    }
}

impl Drop for LoadingGuard {
    fn drop(&mut self) {
        if !self.finished {
            *lock_loading(&self.is_loading) = false;
            self.condvar.notify_all();
        }
    }
}

/// Locks the loading flag. A panic can't leave it half-updated, so a poisoned
/// lock is recovered.
fn lock_loading(is_loading: &Mutex<bool>) -> std::sync::MutexGuard<'_, bool> {
    is_loading.lock().unwrap_or_else(|p| p.into_inner())
}

/// Loads the selected model and installs the outcome. If the selection changed
/// during the load, drops that outcome and loads the new selection instead.
///
/// A switch saves the selection and then calls [`LoadingGuard::start`]. Either
/// this sees the new selection before it finishes, or `start` runs after it
/// finished and begins a new load.
fn load_selected<T, R>(
    mut loading_guard: LoadingGuard,
    selected: impl Fn() -> String,
    load: impl Fn(&str) -> T,
    install: impl Fn(&str, T) -> R,
) -> R {
    loop {
        let model_id = selected();
        let outcome = load(&model_id);
        let installed = loading_guard
            .finish_with(|| (selected() == model_id).then(|| install(&model_id, outcome)));
        if let Some(installed) = installed {
            return installed;
        }
        info!("The selected model changed while {model_id} was loading");
    }
}

impl Drop for TTSManager {
    fn drop(&mut self) {
        self.shutdown_signal.store(true, Ordering::Relaxed);
    }
}

impl TTSManager {
    pub fn new(
        app_handle: &AppHandle,
        model_manager: Arc<ModelManager>,
        voice_manager: Arc<VoiceManager>,
        espeak_paths: (Option<PathBuf>, Option<PathBuf>),
    ) -> Result<Self> {
        let engine: SharedEngineSlot = Arc::new(Mutex::new(EngineSlot::new()));
        let is_loading = Arc::new(Mutex::new(false));
        let loading_condvar = Arc::new(Condvar::new());
        let generation = Arc::new(AtomicU64::new(0));
        let active_request = Arc::new(AtomicU64::new(0));
        let lifecycle_state = Arc::new(AtomicU8::new(TtsLifecycleState::Idle as u8));
        let last_activity = Arc::new(AtomicU64::new(now_ms()));
        let shutdown_signal = Arc::new(AtomicBool::new(false));

        // Spawn idle watcher thread
        {
            let engine = Arc::clone(&engine);
            let app_handle = app_handle.clone();
            let last_activity = Arc::clone(&last_activity);
            let shutdown_signal = Arc::clone(&shutdown_signal);
            let active_request = Arc::clone(&active_request);

            thread::spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(10));

                    if shutdown_signal.load(Ordering::Relaxed) {
                        break;
                    }

                    // Speech in progress counts as activity, so the timeout runs from when
                    // speech last ended and a long read is never unloaded partway through.
                    if active_request.load(Ordering::SeqCst) != 0 {
                        last_activity.store(now_ms(), Ordering::Relaxed);
                        continue;
                    }

                    let settings = get_settings(&app_handle);
                    let timeout_seconds = settings.model_unload_timeout.to_seconds();

                    if let Some(limit_seconds) = timeout_seconds {
                        // Immediate unloading happens when playback finishes or is cancelled
                        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately {
                            continue;
                        }

                        let last = last_activity.load(Ordering::Relaxed);
                        let now = now_ms();

                        if now.saturating_sub(last) > limit_seconds * 1000 {
                            // Checked and unloaded under one lock.
                            let unloaded = {
                                let mut slot = lock_slot(&engine);
                                let was_loaded = slot.is_loaded();
                                slot.unload();
                                was_loaded
                            };
                            if unloaded {
                                emit_model_state(&app_handle, "unloaded", None);
                                info!("TTS model unloaded due to inactivity");
                            }
                        }
                    }
                }
                debug!("TTS idle watcher thread shutting down gracefully");
            });
        }

        Ok(Self {
            engine,
            app_handle: app_handle.clone(),
            model_manager,
            voice_manager,
            is_loading,
            loading_condvar,
            generation,
            active_request,
            lifecycle_state,
            current_read: Arc::new(Mutex::new(None)),
            voice_preview: Mutex::new(None),
            voice_list_requests: AtomicUsize::new(0),
            last_activity,
            shutdown_signal,
            espeak_ng_path: espeak_paths.0,
            espeak_ng_data_path: espeak_paths.1,
        })
    }

    /// Begins a new TTS request when idle.
    /// If a request is already active, this toggles it off and returns `None`.
    /// A new request replaces a voice preview.
    pub fn begin_request_or_toggle_stop(&self) -> Option<u64> {
        if !self.stop_voice_preview() && self.active_request.load(Ordering::SeqCst) != 0 {
            self.stop();
            return None;
        }
        self.begin_request()
    }

    /// Begins a new TTS request when idle.
    /// If a request is already active, this leaves it alone and returns `None`.
    /// Also returns `None` during a voice recording, which would hear the speech.
    fn begin_request(&self) -> Option<u64> {
        let request_id = claim_request(&self.generation, &self.active_request)?;
        // After the claim, so that a recording that starts now stops the request.
        if self.voice_manager.is_recording() {
            self.stop_if_request_active(request_id);
            let message = "Parrot can't read aloud while it records a voice.";
            let _ = self.app_handle.emit("tts-error", message);
            return None;
        }
        self.set_lifecycle_state(TtsLifecycleState::Processing);
        Some(request_id)
    }

    pub fn is_request_active(&self, request_id: u64) -> bool {
        request_is_active(&self.generation, &self.active_request, request_id)
    }

    pub fn stop_if_request_active(&self, request_id: u64) -> bool {
        let is_active_request = self.active_request.load(Ordering::SeqCst) == request_id;
        if !is_active_request {
            return false;
        }

        if self
            .generation
            .compare_exchange(
                request_id,
                request_id.wrapping_add(1),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }

        clear_active_request_if_owned(&self.active_request, request_id);
        self.transition_to_idle_and_stop_playback();
        debug!("TTS playback stopped for request {}", request_id);
        true
    }

    /// Loads the selected model in the background, replacing another loaded
    /// model. No-op if it is already loaded. A load already running picks up a
    /// new selection itself.
    pub fn initiate_model_load(&self) {
        let is_current =
            || self.get_current_model().as_deref() == Some(&selected_model_id(&self.app_handle));
        let Some(loading_guard) =
            LoadingGuard::start(&self.is_loading, &self.loading_condvar, is_current)
        else {
            return;
        };
        if self.is_model_loaded() {
            self.unload_model();
        }

        let engine = Arc::clone(&self.engine);
        let app_handle = self.app_handle.clone();
        let model_manager = Arc::clone(&self.model_manager);
        let espeak_ng_path = self.espeak_ng_path.clone();
        let espeak_ng_data_path = self.espeak_ng_data_path.clone();

        thread::spawn(move || {
            // Whether the frontend was told that a load started.
            let announced = Cell::new(false);

            let load = |model_id: &str| {
                if model_id.is_empty() {
                    return Err(
                        "No speech model is selected. Choose one on the Models page.".to_string(),
                    );
                }
                let Some(model_info) = model_manager.get_model_info(model_id) else {
                    return Err(format!("Model not found: {model_id}"));
                };
                let model_dir = model_manager.model_dir(&model_info);
                if !model_dir.is_dir() {
                    return Err(format!("{} isn't downloaded", model_info.name));
                }

                info!("Loading {} model from {:?}", model_info.name, model_dir);
                emit_model_state(&app_handle, "loading_started", None);
                announced.set(true);
                catch_engine_panic(|| {
                    let family = model_families::family_for(&model_info.engine_type);
                    let mut loaded = family.load(&LoadContext {
                        model_dir: &model_dir,
                        espeak_bin: espeak_ng_path.clone(),
                        espeak_data: espeak_ng_data_path.clone(),
                    })?;
                    info!("Warming up {} pipeline...", model_info.name);
                    let voices = loaded.list_voices();
                    if let Some(voice) = voices.first() {
                        let _ = loaded.synthesize("Hello.", &voice.id, 1.0);
                    }
                    Ok((loaded, voices))
                })
                .unwrap_or_else(|EnginePanicked| Err("the speech engine crashed".to_string()))
                .map_err(|e| {
                    format!(
                        "Failed to load {} from {}: {}",
                        model_info.name,
                        model_dir.display(),
                        e
                    )
                })
            };

            let install = |model_id: &str, outcome: Result<(TtsEngine, Vec<Voice>), String>| {
                let (loaded, voices) = outcome?;
                lock_slot(&engine).load(loaded, voices, model_id.to_string());
                Ok::<_, String>(model_id.to_string())
            };

            let selected = || selected_model_id(&app_handle);
            match load_selected(loading_guard, selected, load, install) {
                Ok(model_id) => {
                    info!("{} model loaded successfully", model_id);
                    emit_model_state(&app_handle, "loaded", None);
                }
                Err(error_msg) => {
                    error!("{}", error_msg);
                    if announced.get() {
                        hide_speaking_overlay(&app_handle);
                        emit_model_state(&app_handle, "loading_failed", Some(error_msg.clone()));
                    }
                    let _ = app_handle.emit("tts-error", error_msg);
                }
            }
        });
    }

    /// Stop any in-progress TTS playback or processing.
    pub fn stop(&self) {
        let request_id = self.active_request.swap(0, Ordering::SeqCst);
        if request_id != 0 {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        self.transition_to_idle_and_stop_playback();
        debug!("TTS playback stopped");
    }

    /// Runs `apply`, which changes a setting such as the speed or the model.
    /// A read in progress stops first and then starts again from the sentence
    /// that was playing, so the change is heard at once. A voice preview only
    /// stops.
    pub fn restart_read(&self, apply: impl FnOnce()) {
        if self.stop_voice_preview() {
            self.maybe_unload_immediately("the voice preview");
        }
        let rest = {
            let current_read = lock_read(&self.current_read);
            let active_request = self.active_request.load(Ordering::SeqCst);
            current_read
                .as_ref()
                .filter(|read| read.request_id == active_request)
                .and_then(CurrentRead::rest)
        };
        let Some(speech) = rest else {
            apply();
            return;
        };
        self.stop();

        // The restarted read is claimed before the change, because a model
        // change can wait seconds for the chunk being synthesized. A stop
        // during that wait then cancels the restart. If another read started
        // since the stop, that read wins.
        let request_id = self.begin_request();
        if request_id.is_some() {
            show_processing_overlay(&self.app_handle);
        }
        apply();

        let Some(request_id) = request_id else {
            info!("Not restarting the read, because another read started");
            return;
        };
        info!("Restarting the read with the changed setting");
        self.start(speech, request_id);
    }

    /// Speaks a phrase with `recorded`, or else with the selected voice, instead
    /// of any speech in progress. Does nothing more if other speech starts first.
    pub fn preview_voice(&self, recorded: Option<ClonedVoice>) {
        self.stop();
        let Some(request_id) = self.begin_request() else {
            return;
        };
        self.initiate_model_load();
        let preview = self.start(Speech::VoicePreview(recorded.map(Arc::new)), request_id);
        *self.lock_voice_preview() = preview;
    }

    /// Waits until the latest voice preview ends.
    pub fn wait_for_voice_preview(&self) {
        let is_running = || {
            self.lock_voice_preview()
                .as_ref()
                .is_some_and(|preview| !preview.is_finished())
        };
        while is_running() {
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn lock_voice_preview(&self) -> MutexGuard<'_, Option<JoinHandle<()>>> {
        self.voice_preview.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stops a voice preview, and no other speech. Returns whether one was
    /// in progress.
    pub fn stop_voice_preview(&self) -> bool {
        let preview = lock_read(&self.current_read)
            .as_ref()
            .filter(|read| matches!(read.speech, Speech::VoicePreview(_)))
            .map(|read| read.request_id);
        preview.is_some_and(|request_id| self.stop_if_request_active(request_id))
    }

    pub fn is_model_loaded(&self) -> bool {
        engine_is_loaded(&self.engine)
    }

    /// Returns the selected model's voices.
    /// Triggers loading when needed and waits for the load cycle to finish.
    pub fn get_available_voices(&self) -> Result<Vec<Voice>> {
        self.voice_list_requests.fetch_add(1, Ordering::SeqCst);
        let voices = self.load_voice_list();
        self.voice_list_requests.fetch_sub(1, Ordering::SeqCst);
        voices
    }

    fn load_voice_list(&self) -> Result<Vec<Voice>> {
        if !self.is_model_loaded() {
            self.initiate_model_load();
            self.wait_for_pending_model_load()?;
        }

        if !engine_is_loaded(&self.engine) {
            return Err(anyhow!(
                "The speech model is not loaded. Install model files and try again."
            ));
        }

        let voices = available_voices(&self.engine, &self.model_manager, &self.voice_manager);

        if voices.is_empty() {
            return Err(anyhow!("The speech model has no voices."));
        }

        Ok(voices)
    }

    /// Returns the loaded model's id, `None` when nothing is loaded.
    pub fn get_current_model(&self) -> Option<String> {
        lock_slot(&self.engine).model_id.clone()
    }

    /// Unload the engine from memory and emit a model-state-changed event.
    pub fn unload_model(&self) {
        lock_slot(&self.engine).unload();
        emit_model_state(&self.app_handle, "unloaded", None);
        info!("TTS model unloaded");
    }

    /// Unloads the model immediately if the ModelUnloadTimeout setting is set to Immediately.
    pub fn maybe_unload_immediately(&self, context: &str) {
        let settings = get_settings(&self.app_handle);
        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately
            && self.is_model_loaded()
        {
            info!("Immediately unloading TTS model after {}", context);
            self.unload_model();
        }
    }

    /// Like `maybe_unload_immediately`, for a request that was cancelled before
    /// its model finished loading, when there was nothing to unload yet. Keeps
    /// a model that a newer request or the voice list is waiting for.
    fn unload_after_cancelled_load(&self) {
        if self.active_request.load(Ordering::SeqCst) == 0
            && self.voice_list_requests.load(Ordering::SeqCst) == 0
        {
            self.maybe_unload_immediately("a cancelled load");
        }
    }

    /// Pause/resume active speech.
    /// Returns `true` when playback is paused, `false` when resumed.
    pub fn toggle_pause(&self) -> Result<bool> {
        let current_read = lock_read(&self.current_read);
        let Some(playback) = current_read.as_ref().and_then(|r| r.playback.as_ref()) else {
            return Err(anyhow!("No active TTS playback"));
        };

        match self.current_lifecycle_state() {
            TtsLifecycleState::Speaking => {
                playback.set_paused(true);
                self.set_lifecycle_state(TtsLifecycleState::Paused);
                Ok(true)
            }
            TtsLifecycleState::Paused => {
                playback.set_paused(false);
                self.set_lifecycle_state(TtsLifecycleState::Speaking);
                Ok(false)
            }
            _ => Err(anyhow!("TTS playback is not in a pausable state")),
        }
    }

    /// Continues a read from its previous or next sentence. Does nothing
    /// before the read starts to speak.
    pub fn skip_sentence(&self, skip: SentenceSkip) {
        let current_read = lock_read(&self.current_read);
        let playback = current_read.as_ref().and_then(|r| r.playback.as_ref());
        if let (Some(playback), TtsLifecycleState::Speaking | TtsLifecycleState::Paused) =
            (playback, self.current_lifecycle_state())
        {
            playback.skip(skip);
        }
    }

    /// Synthesize and play for a previously-started request.
    pub fn speak(&self, text: String, request_id: u64) {
        self.start(Speech::Text { text, resume: None }, request_id);
    }

    /// Speaks for a request on a new thread. `None` if the request has ended.
    fn start(&self, speech: Speech, request_id: u64) -> Option<JoinHandle<()>> {
        // Record activity timestamp for idle watcher
        self.last_activity.store(now_ms(), Ordering::Relaxed);

        let engine = Arc::clone(&self.engine);
        let is_loading = Arc::clone(&self.is_loading);
        let condvar = Arc::clone(&self.loading_condvar);
        let generation = Arc::clone(&self.generation);
        let active_request = Arc::clone(&self.active_request);
        let lifecycle_state = Arc::clone(&self.lifecycle_state);
        let app_handle = self.app_handle.clone();
        let model_manager = Arc::clone(&self.model_manager);
        let voice_manager = Arc::clone(&self.voice_manager);
        let current_read = Arc::clone(&self.current_read);
        {
            // Checked under the lock, so a stale request can't replace the
            // entry of a newer read. Whatever ended the request cleaned up.
            let mut current = lock_read(&current_read);
            if !request_is_active(&generation, &active_request, request_id) {
                debug!("Not starting request {request_id}, because it is no longer active");
                return None;
            }
            *current = Some(CurrentRead {
                request_id,
                speech: speech.clone(),
                playback: None,
            });
        }

        Some(thread::spawn(move || {
            let started_at = Instant::now();

            // Ends this request with an error the user sees.
            let fail = |message: &str| {
                error!("{message}");
                if set_idle_and_cleanup_for_request(
                    &generation,
                    &active_request,
                    request_id,
                    &lifecycle_state,
                    &current_read,
                    &app_handle,
                ) {
                    let _ = app_handle.emit("tts-error", message);
                }
            };

            // Waits for a model load to finish, and releases the lock at once.
            drop(
                condvar
                    .wait_while(lock_loading(&is_loading), |loading| *loading)
                    .unwrap_or_else(|p| p.into_inner()),
            );

            if !request_is_active(&generation, &active_request, request_id) {
                if let Some(manager) = app_handle.try_state::<Arc<TTSManager>>() {
                    manager.unload_after_cancelled_load();
                }
                return;
            }

            if !engine_is_loaded(&engine) {
                // The loader has already reported why the model isn't loaded.
                set_idle_and_cleanup_for_request(
                    &generation,
                    &active_request,
                    request_id,
                    &lifecycle_state,
                    &current_read,
                    &app_handle,
                );
                return;
            }

            let tts_settings = get_settings(&app_handle);
            let tts_speed = tts_settings.tts_speed;

            let resolved_language: Option<String> = if tts_settings.selected_language == "auto" {
                tauri_plugin_os::locale().map(|l| l.replace('_', "-"))
            } else {
                Some(tts_settings.selected_language.clone())
            };
            let voices = available_voices(&engine, &model_manager, &voice_manager);
            let saved_voice = tts_settings
                .selected_voices
                .get(&tts_settings.selected_model);
            let Some(selected_voice) = choose_voice(
                &voices,
                saved_voice.map(String::as_str),
                resolved_language.as_deref(),
            ) else {
                fail("The speech model has no voices.");
                return;
            };
            let (voice, cloned_voice) = match &speech {
                Speech::VoicePreview(Some(recorded)) => {
                    (recorded.describe(), Some(Arc::clone(recorded)))
                }
                _ => (
                    selected_voice.clone(),
                    voice_manager.find(&selected_voice.id),
                ),
            };

            let language = primary_language(&voice.language);
            let min_chars = model_manager
                .get_model_info(&tts_settings.selected_model)
                .map_or(0, |model| {
                    model_families::family_for(&model.engine_type).min_chunk_chars()
                });
            let Resume { chunks, start } = match &speech {
                Speech::Text {
                    resume: Some(resume),
                    ..
                } => resume.clone().split_again(&language, min_chars),
                Speech::Text { text, resume: None } => Resume {
                    chunks: split_for_playback(&normalize_text_for_tts(text), &language, min_chars),
                    start: 0,
                },
                Speech::VoicePreview(_) => Resume {
                    chunks: split_for_playback(preview_phrase(&language), &language, min_chars),
                    start: 0,
                },
            };
            if chunks.is_empty() {
                fail("No readable text found for TTS.");
                return;
            }

            let stream = match open_output_stream(&app_handle) {
                Ok(s) => s,
                Err(e) => {
                    fail(&e);
                    return;
                }
            };

            let total_chunks = chunks.len();
            let total_chars: usize = chunks.iter().map(|c| c.text.len()).sum();
            debug!(
                "TTS split into {} chunks ({} chars) (voice={})",
                total_chunks, total_chars, voice.id
            );
            let playback = Arc::new(Playback::new(stream.mixer(), chunks, start));
            match lock_read(&current_read)
                .as_mut()
                .filter(|read| read.request_id == request_id)
            {
                Some(read) => read.playback = Some(Arc::clone(&playback)),
                // Whatever ended the request removed its entry.
                None => return,
            }

            // Ends this request after a stop or a newer request replaced it.
            let abandon = || {
                playback.stop();
                clear_active_request_if_owned(&active_request, request_id);
                clear_read_if_owned(&current_read, request_id);
            };

            let mut total_synth_secs = 0.0_f32;
            let mut started_playback = false;

            loop {
                if !request_is_active(&generation, &active_request, request_id) {
                    abandon();
                    return;
                }

                // A skip can change which chunk is next, so this asks each time.
                let Some(chunk_index) = playback.missing_chunk() else {
                    if playback.is_finished() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let chunk = &playback.chunks()[chunk_index].text;
                let synth_start = Instant::now();

                // Take the engine out of its slot so the mutex is released
                // during the (potentially long) synthesize() call. The slot
                // still reports the model as loaded while it is in use.
                let (speech_engine, load_epoch) = match take_engine_for_active_request(
                    &engine,
                    &generation,
                    &active_request,
                    request_id,
                ) {
                    TakeEngine::Taken(e, epoch) => (e, epoch),
                    TakeEngine::Cancelled => {
                        abandon();
                        return;
                    }
                    TakeEngine::Unloaded => {
                        fail("The speech model was unloaded during speech. Try again.");
                        return;
                    }
                };

                if !request_is_active(&generation, &active_request, request_id) {
                    lock_slot(&engine).give_back(speech_engine, load_epoch);
                    abandon();
                    return;
                }

                // Synthesize WITHOUT holding the mutex lock. The closure owns the
                // engine, so a panic drops it instead of leaving it half-updated.
                let synth_outcome = catch_engine_panic(|| {
                    let mut speech_engine = speech_engine;
                    let result = match &cloned_voice {
                        Some(cloned) => speech_engine.synthesize_cloned(chunk, cloned, tts_speed),
                        None => speech_engine.synthesize(chunk, &voice.id, tts_speed),
                    };
                    (speech_engine, result)
                });
                let synth_result = match synth_outcome {
                    Ok((speech_engine, result)) => {
                        // Put the engine back, unless the model was unloaded or
                        // reloaded meanwhile; then this stale engine is dropped.
                        lock_slot(&engine).give_back(speech_engine, load_epoch);
                        result.map_err(|e| format!("TTS synthesis failed: {}", e))
                    }
                    Err(EnginePanicked) => {
                        // The next request loads the model again.
                        let unloaded = lock_slot(&engine).unload_lost_engine(load_epoch);
                        if unloaded {
                            emit_model_state(&app_handle, "unloaded", None);
                        }
                        Err("The speech engine crashed. Try again.".to_string())
                    }
                };

                let synth_elapsed_secs = synth_start.elapsed().as_secs_f32();

                if !request_is_active(&generation, &active_request, request_id) {
                    abandon();
                    return;
                }

                let synthesis = match synth_result {
                    Ok(synthesis) => synthesis,
                    Err(err) => {
                        fail(&err);
                        return;
                    }
                };

                total_synth_secs += synth_elapsed_secs;

                let Some(sample_rate) = NonZero::new(synthesis.sample_rate) else {
                    fail("TTS synthesis failed: the sample rate is zero");
                    return;
                };
                if synthesis.samples.is_empty() {
                    playback.insert(chunk_index, synthesis.samples, sample_rate);
                    continue;
                }

                let chunk_audio_seconds =
                    synthesis.samples.len() as f32 / synthesis.sample_rate as f32;
                playback.insert(chunk_index, synthesis.samples, sample_rate);

                if !started_playback {
                    // Held so that a stop either prevents this or undoes it.
                    let current = lock_read(&current_read);
                    if !request_is_active(&generation, &active_request, request_id) {
                        drop(current);
                        abandon();
                        return;
                    }
                    started_playback = true;
                    lifecycle_state.store(TtsLifecycleState::Speaking as u8, Ordering::SeqCst);
                    if matches!(speech, Speech::Text { .. }) {
                        let caption = current_caption(&playback);
                        show_speaking_overlay(&app_handle, caption.clone());
                        crate::shortcut::register_play_pause_shortcut(&app_handle);

                        let playback = Arc::clone(&playback);
                        let generation = Arc::clone(&generation);
                        let active_request = Arc::clone(&active_request);
                        let app_handle = app_handle.clone();
                        thread::spawn(move || {
                            let is_active =
                                || request_is_active(&generation, &active_request, request_id);
                            follow_playback(&playback, caption, is_active, &app_handle);
                        });
                    }

                    info!(
                        "TTS playback started in {}ms (buffered={:.2}s, rtf={:.2}, chunks={}/{})",
                        started_at.elapsed().as_millis(),
                        chunk_audio_seconds,
                        total_synth_secs / chunk_audio_seconds.max(0.001),
                        chunk_index + 1,
                        total_chunks,
                    );
                }

                debug!(
                    "TTS chunk {}/{} synthesized in {}ms ({:.2}s audio, rtf={:.2})",
                    chunk_index + 1,
                    total_chunks,
                    (synth_elapsed_secs * 1000.0) as u64,
                    chunk_audio_seconds,
                    synth_elapsed_secs / chunk_audio_seconds.max(0.001),
                );
            }

            if !started_playback {
                fail("TTS generated empty audio output.");
                return;
            }

            if set_idle_and_cleanup_for_request(
                &generation,
                &active_request,
                request_id,
                &lifecycle_state,
                &current_read,
                &app_handle,
            ) {
                if let Speech::Text { text, .. } = speech {
                    let synthesized = playback.synthesized();
                    info!(
                        "TTS playback finished in {}ms ({:.2}s audio)",
                        started_at.elapsed().as_millis(),
                        synthesized.samples.len() as f32 / synthesized.sample_rate as f32
                    );

                    // Save to history, unless its database couldn't be opened.
                    if let Some(history_manager) = app_handle.try_state::<Arc<HistoryManager>>() {
                        if let Err(e) = history_manager.save_synthesis(
                            synthesized.samples,
                            synthesized.partial_text.unwrap_or(text),
                            synthesized.sample_rate,
                        ) {
                            error!("Failed to save TTS history entry: {}", e);
                        }
                    }
                } else {
                    info!("Voice preview finished");
                }

                if let Some(manager) = app_handle.try_state::<Arc<TTSManager>>() {
                    manager.maybe_unload_immediately("playback");
                }
            }
        }))
    }

    fn current_lifecycle_state(&self) -> TtsLifecycleState {
        match self.lifecycle_state.load(Ordering::SeqCst) {
            1 => TtsLifecycleState::Processing,
            2 => TtsLifecycleState::Speaking,
            3 => TtsLifecycleState::Paused,
            _ => TtsLifecycleState::Idle,
        }
    }

    fn set_lifecycle_state(&self, state: TtsLifecycleState) {
        self.lifecycle_state.store(state as u8, Ordering::SeqCst);
    }

    fn transition_to_idle_and_stop_playback(&self) {
        self.active_request.store(0, Ordering::SeqCst);
        {
            // Every other change of the state of a read is made under this lock
            // too, so none can follow this one.
            let mut current_read = lock_read(&self.current_read);
            if let Some(playback) = current_read.take().and_then(|read| read.playback) {
                playback.stop();
            }
            self.set_lifecycle_state(TtsLifecycleState::Idle);
        }

        end_speech_ui(&self.app_handle);
    }

    fn wait_for_pending_model_load(&self) -> Result<()> {
        let (_loading, wait) = self
            .loading_condvar
            .wait_timeout_while(
                lock_loading(&self.is_loading),
                Duration::from_secs(30),
                |loading| *loading,
            )
            .unwrap_or_else(|p| p.into_inner());
        if wait.timed_out() {
            return Err(anyhow!(
                "Timed out while waiting for the speech model to load."
            ));
        }
        Ok(())
    }
}

/// Keeps the overlay's caption at the text playing now. `shown` is the caption
/// it shows already. Runs on a dedicated thread until the request ends.
fn follow_playback(
    playback: &Playback,
    mut shown: OverlayCaption,
    is_active: impl Fn() -> bool,
    app_handle: &AppHandle,
) {
    while is_active() {
        let caption = current_caption(playback);
        if caption != shown {
            show_overlay_caption(app_handle, &caption);
            shown = caption;
        }
        thread::sleep(OVERLAY_TICK);
    }
}

fn current_caption(playback: &Playback) -> OverlayCaption {
    let position = playback.position();
    OverlayCaption {
        text: caption_at(&playback.chunks()[position.chunk].text, position.progress),
        has_next_sentence: position.has_next_sentence,
    }
}

/// The caption to show when `progress` (0 to 1) of a chunk has played. A chunk
/// longer than one caption is shown as several, each for its share of the audio
/// by character count.
fn caption_at(chunk: &str, progress: f32) -> String {
    let mut captions = caption_pages(chunk);
    let total_chars: usize = captions.iter().map(|c| c.chars().count()).sum();
    let mut chars_so_far = 0;
    let playing = captions.iter().position(|caption| {
        chars_so_far += caption.chars().count();
        progress * (total_chars as f32) < chars_so_far as f32
    });
    match playing {
        Some(index) => captions.swap_remove(index),
        None => captions.pop().unwrap_or_default(),
    }
}

/// What a voice says in a preview, in its own language.
fn preview_phrase(language: &str) -> &'static str {
    match language {
        "ar" => "مرحباً! هذا صوتي، ويمكنني قراءة أي نص تحدده.",
        "bn" => "হ্যালো! এটি আমার কণ্ঠস্বর, এবং আপনার নির্বাচিত যেকোনো লেখা আমি পড়তে পারি।",
        "cs" => "Dobrý den! Toto je můj hlas a umím přečíst jakýkoli text, který vyberete.",
        "de" => "Hallo! Das ist meine Stimme, und ich kann jeden Text vorlesen, den du auswählst.",
        "es" => "¡Hola! Esta es mi voz, y puedo leer cualquier texto que selecciones.",
        "fa" => "سلام! این صدای من است و می‌توانم هر متنی را که انتخاب کنید بخوانم.",
        "fr" => "Bonjour ! Voici ma voix, et je peux lire tout texte que vous sélectionnez.",
        "hi" => "नमस्ते! यह मेरी आवाज़ है, और यह चुने हुए टेक्स्ट को पढ़ती है।",
        "id" => "Halo! Ini suara saya, dan saya bisa membacakan teks apa pun yang Anda pilih.",
        "it" => "Ciao! Questa è la mia voce, e posso leggere qualsiasi testo selezionato.",
        "ja" => "こんにちは！これが私の声です。選択したテキストを読み上げます。",
        "ko" => "안녕하세요! 이것은 제 목소리이고, 선택한 텍스트를 읽어 드립니다.",
        "nl" => "Hallo! Dit is mijn stem, en ik kan elke tekst voorlezen die je selecteert.",
        "pl" => "Cześć! To jest mój głos i mogę przeczytać każdy zaznaczony tekst.",
        "pt" => "Olá! Esta é a minha voz, e posso ler qualquer texto que você selecionar.",
        "ru" => "Здравствуйте! Это мой голос, и я могу прочитать любой выделенный текст.",
        "sv" => "Hej! Det här är min röst, och jag kan läsa upp all text som du markerar.",
        "th" => "สวัสดี นี่คือเสียงของฉัน และฉันสามารถอ่านข้อความที่คุณเลือกได้",
        "tr" => "Merhaba! Bu benim sesim ve seçtiğiniz her metni okuyabilirim.",
        "uk" => "Вітаю! Це мій голос, і я можу прочитати будь-який виділений текст.",
        "ur" => "سلام! یہ میری آواز ہے، اور یہ آپ کا منتخب کردہ متن پڑھتی ہے۔",
        "vi" => "Xin chào! Đây là giọng của tôi, và tôi có thể đọc bất kỳ văn bản nào bạn chọn.",
        "zh" => "你好！这是我的声音。我可以朗读你选中的文字。",
        _ => "Hello! This is my voice, and I can read any text you select.",
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

type TtsEngine = Box<dyn SpeechEngine>;

type SharedEngineSlot = Arc<Mutex<EngineSlot<TtsEngine>>>;

/// Where the engine is.
enum SlotState<E> {
    Unloaded,
    /// Loaded and free to take.
    Ready(E),
    /// Loaded, but a request has taken it out to synthesize.
    InUse,
}

/// Holds the loaded engine, its model's ID and the voices it offers. A request
/// takes the engine out while it synthesizes, and the model still counts as
/// loaded. Each load gets a new epoch: an engine given back after the model
/// was unloaded or reloaded is dropped, so it never replaces a newer engine.
struct EngineSlot<E> {
    state: SlotState<E>,
    epoch: u64,
    /// The loaded model's ID. It changes with the engine under the same lock,
    /// so the two always agree.
    model_id: Option<String>,
    voices: Vec<Voice>,
}

impl<E> EngineSlot<E> {
    fn new() -> Self {
        Self {
            state: SlotState::Unloaded,
            epoch: 0,
            model_id: None,
            voices: Vec::new(),
        }
    }

    fn is_loaded(&self) -> bool {
        !matches!(self.state, SlotState::Unloaded)
    }

    fn load(&mut self, engine: E, voices: Vec<Voice>, model_id: String) {
        self.epoch += 1;
        self.state = SlotState::Ready(engine);
        self.model_id = Some(model_id);
        self.voices = voices;
    }

    fn unload(&mut self) {
        self.state = SlotState::Unloaded;
        self.model_id = None;
        self.voices.clear();
    }

    /// Takes the engine if it is free, with the epoch to give it back under.
    fn take(&mut self) -> Option<(E, u64)> {
        match std::mem::replace(&mut self.state, SlotState::InUse) {
            SlotState::Ready(engine) => Some((engine, self.epoch)),
            other => {
                self.state = other;
                None
            }
        }
    }

    /// Puts the engine back if it is still the current load's engine.
    /// Otherwise drops it. Returns whether it was put back.
    fn give_back(&mut self, engine: E, epoch: u64) -> bool {
        if matches!(self.state, SlotState::InUse) && self.epoch == epoch {
            self.state = SlotState::Ready(engine);
            true
        } else {
            false
        }
    }

    /// Unloads the model if its engine, taken out under `epoch`, was lost to a
    /// panic. Returns whether it was unloaded: a model unloaded or reloaded
    /// meanwhile is left as it is.
    fn unload_lost_engine(&mut self, epoch: u64) -> bool {
        if matches!(self.state, SlotState::InUse) && self.epoch == epoch {
            self.unload();
            true
        } else {
            false
        }
    }
}

/// A speech engine call panicked. The cause is already logged.
#[derive(Debug)]
struct EnginePanicked;

/// Runs a speech engine call, so that a panic inside it fails the call and not
/// the thread. `call` must own any engine it changes: a panic can leave the
/// engine half-updated, so it must not be used again.
fn catch_engine_panic<T>(call: impl FnOnce() -> T) -> std::result::Result<T, EnginePanicked> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)).map_err(|_| EnginePanicked)
}

/// Locks the slot. The slot's fields stay consistent after a panic, so a
/// poisoned lock is recovered.
fn lock_slot<E>(slot: &Mutex<EngineSlot<E>>) -> std::sync::MutexGuard<'_, EngineSlot<E>> {
    slot.lock().unwrap_or_else(|p| p.into_inner())
}

fn engine_is_loaded<E>(slot: &Mutex<EngineSlot<E>>) -> bool {
    lock_slot(slot).is_loaded()
}

/// The loaded model's voices, and then the cloned ones that it can speak with.
fn available_voices(
    engine: &SharedEngineSlot,
    models: &ModelManager,
    cloned: &VoiceManager,
) -> Vec<Voice> {
    let (model_id, mut voices) = {
        let slot = lock_slot(engine);
        (slot.model_id.clone(), slot.voices.clone())
    };
    let model = model_id.and_then(|id| models.get_model_info(&id));
    if let Some(model) = model.filter(|model| model.supports_voice_cloning) {
        voices.extend(cloned.list(&model.supported_languages));
    }
    voices
}

/// Marks a new request as active and returns its ID, if no request is active.
/// It claims the active slot before it advances the generation, so a failed
/// claim leaves an active request untouched and two callers can't both win.
fn claim_request(generation: &Arc<AtomicU64>, active_request: &Arc<AtomicU64>) -> Option<u64> {
    let current = generation.load(Ordering::SeqCst);
    let request_id = current.wrapping_add(1);
    active_request
        .compare_exchange(0, request_id, Ordering::SeqCst, Ordering::SeqCst)
        .ok()?;
    if generation
        .compare_exchange(current, request_id, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // A stop ran in between. Give the slot back if it is still ours.
        clear_active_request_if_owned(active_request, request_id);
        return None;
    }
    Some(request_id)
}

fn request_is_active(
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
) -> bool {
    generation.load(Ordering::SeqCst) == request_id
        && active_request.load(Ordering::SeqCst) == request_id
}

/// Result of waiting for the engine.
enum TakeEngine<E> {
    /// The engine and the epoch to give it back under.
    Taken(E, u64),
    /// The request was cancelled or replaced while waiting.
    Cancelled,
    /// The model was unloaded while waiting.
    Unloaded,
}

/// Takes the engine out of its slot so synthesis can proceed without holding
/// the mutex, waiting while another request is using it.
/// The caller gives it back with `EngineSlot::give_back` after synthesis.
fn take_engine_for_active_request<E>(
    engine_slot: &Mutex<EngineSlot<E>>,
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
) -> TakeEngine<E> {
    loop {
        if !request_is_active(generation, active_request, request_id) {
            return TakeEngine::Cancelled;
        }

        let mut guard = match engine_slot.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => {
                thread::sleep(ENGINE_LOCK_POLL_INTERVAL);
                continue;
            }
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        if !guard.is_loaded() {
            return TakeEngine::Unloaded;
        }
        if let Some((engine, epoch)) = guard.take() {
            return TakeEngine::Taken(engine, epoch);
        }
        // Another request is synthesizing; wait for it to give the engine back.
        drop(guard);
        thread::sleep(ENGINE_LOCK_POLL_INTERVAL);
    }
}

/// Ends a request: releases its slot and its playback, and if it was still the
/// active request, returns to idle and hides the UI. Returns whether it was.
fn set_idle_and_cleanup_for_request(
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
    lifecycle_state: &Arc<AtomicU8>,
    current_read: &Mutex<Option<CurrentRead>>,
    app_handle: &AppHandle,
) -> bool {
    let was_active = request_is_active(generation, active_request, request_id);
    clear_active_request_if_owned(active_request, request_id);
    clear_read_if_owned(current_read, request_id);
    // A request that was stopped or replaced leaves the state and the UI to
    // whatever ended it.
    if was_active {
        lifecycle_state.store(TtsLifecycleState::Idle as u8, Ordering::SeqCst);
        end_speech_ui(app_handle);
    }
    was_active
}

/// Hides the overlay and releases the play/pause shortcut, however speech ends.
fn end_speech_ui(app_handle: &AppHandle) {
    hide_speaking_overlay(app_handle);
    crate::shortcut::unregister_play_pause_shortcut(app_handle);
}

fn clear_active_request_if_owned(active_request: &Arc<AtomicU64>, request_id: u64) {
    let _ = active_request.compare_exchange(request_id, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// Locks the current read. Taking or replacing it can't leave it half-updated,
/// so a poisoned lock is recovered.
fn lock_read(current_read: &Mutex<Option<CurrentRead>>) -> MutexGuard<'_, Option<CurrentRead>> {
    current_read.lock().unwrap_or_else(|p| p.into_inner())
}

fn clear_read_if_owned(current_read: &Mutex<Option<CurrentRead>>, request_id: u64) {
    let mut current_read = lock_read(current_read);
    if let Some(read) = current_read.take_if(|read| read.request_id == request_id) {
        if let Some(playback) = read.playback {
            playback.stop();
        }
    }
}

/// The selected model's ID, empty when no model is selected.
fn selected_model_id(app_handle: &AppHandle) -> String {
    get_settings(app_handle).selected_model
}

fn open_output_stream(app_handle: &AppHandle) -> std::result::Result<MixerDeviceSink, String> {
    let settings = get_settings(app_handle);
    let selected_name = settings
        .selected_output_device
        .clone()
        .unwrap_or_else(|| "default".to_string());

    if selected_name != "default" {
        let host = cpal::default_host();
        if let Ok(devices) = host.output_devices() {
            for device in devices {
                let Ok(desc) = device.description() else {
                    continue;
                };
                if desc.name() == selected_name {
                    return DeviceSinkBuilder::from_device(device)
                        .and_then(|builder| builder.open_stream())
                        .map_err(|e| format!("Failed to open selected output device: {}", e));
                }
            }
            error!(
                "Selected output device '{}' not found. Falling back to default.",
                selected_name
            );
        }
    }

    DeviceSinkBuilder::from_default_device()
        .and_then(|builder| builder.open_stream())
        .map_err(|e| format!("Failed to open default audio output: {}", e))
}

/// Longest first chunk. About 1 s of synthesis with Kokoro on an M1 Max.
const FIRST_CHUNK_MAX_CHARS: usize = 80;

/// The sentences of `text`, with the whitespace between them.
fn sentences(text: &str, lang: &str) -> Vec<Chunk> {
    let boundaries = sentencex::get_sentence_boundaries(lang, text);
    let starts = boundaries.iter().map(|sentence| sentence.start_byte);
    // Each one lasts until the next starts, because sentencex leaves out some
    // paragraph breaks in a long text.
    let ends = starts.clone().skip(1).chain([text.len()]);
    starts
        .zip(ends)
        .map(|(start, end)| Chunk {
            text: text[start..end].to_string(),
            starts_sentence: true,
        })
        .collect()
}

fn is_shorter(text: &str, min_chars: usize) -> bool {
    text.trim().chars().count() < min_chars
}

/// Joins each sentence shorter than `min_chars` to the next one, or to the one
/// before it at the end of the text.
fn join_short_sentences(sentences: Vec<Chunk>, min_chars: usize) -> Vec<Chunk> {
    let append = |start: &mut Chunk, end: Chunk| {
        // One space joins paragraphs too, because Pokka splits at line breaks.
        if start.text.ends_with(char::is_whitespace) {
            start.text.truncate(start.text.trim_end().len());
            start.text.push(' ');
        }
        start.text.push_str(&end.text);
        // So the skip buttons still reach a sentence joined to a part of another.
        start.starts_sentence |= end.starts_sentence;
    };
    let mut joined: Vec<Chunk> = Vec::new();
    for sentence in sentences {
        match joined.last_mut() {
            Some(last) if is_shorter(&last.text, min_chars) => append(last, sentence),
            _ => joined.push(sentence),
        }
    }
    if let Some(last) = joined.pop_if(|last| is_shorter(&last.text, min_chars)) {
        match joined.last_mut() {
            Some(previous) => append(previous, last),
            None => joined.push(last),
        }
    }
    joined
}

/// Splits text into sentences to synthesize one at a time, as kokoro.js does.
/// Chunks have at least `min_chars` characters, unless the whole text is shorter.
fn split_for_playback(text: &str, lang: &str, min_chars: usize) -> Vec<Chunk> {
    split_sentences(sentences(text, lang), lang, min_chars)
}

/// Splits long sentences at their clauses. A chunk may be at most as long as the
/// text queued before it (or `FIRST_CHUNK_MAX_CHARS`), so playback never waits
/// for synthesis while synthesis runs at least twice as fast as playback.
fn split_sentences(sentences: Vec<Chunk>, lang: &str, min_chars: usize) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut queued_chars = 0;
    for sentence in join_short_sentences(sentences, min_chars) {
        let mut rest = sentence.text.trim();
        let mut starts_sentence = sentence.starts_sentence;
        while !rest.is_empty() {
            let budget = queued_chars.max(FIRST_CHUNK_MAX_CHARS);
            let end = clause_end(rest, budget, lang, min_chars).unwrap_or(rest.len());
            let chunk = rest[..end].trim();
            queued_chars += chunk.chars().count();
            chunks.push(Chunk {
                text: chunk.to_string(),
                starts_sentence,
            });
            starts_sentence = false;
            rest = rest[end..].trim_start();
        }
    }
    chunks
}

/// When `text` is longer than `budget` characters, returns the byte index just
/// after its last clause boundary within `budget`, trying Kokoro's split points
/// in order (`:;`, then `,—`), as kokoro's `waterfall_last` does. ASCII marks
/// count only before a space, so "3,5" and "10:30" stay whole. Thai has no
/// marks. It puts a space between its phrases and sentences. Both sides of the
/// boundary have at least `min_chars` characters.
fn clause_end(text: &str, budget: usize, lang: &str, min_chars: usize) -> Option<usize> {
    let limit = text.char_indices().nth(budget)?.0;
    let marks: &[&str] = match lang {
        "th" => &[" "],
        _ => &[":;：；؛", ",—，、،"],
    };
    marks.iter().find_map(|marks| {
        text[..limit].char_indices().rev().find_map(|(i, ch)| {
            let end = i + ch.len_utf8();
            let boundary = marks.contains(ch)
                && (!ch.is_ascii_punctuation() || text[end..].starts_with(char::is_whitespace))
                && !is_shorter(&text[..end], min_chars)
                && !is_shorter(&text[end..], min_chars);
            boundary.then_some(end)
        })
    })
}

/// Most characters the overlay shows at once: about two lines of its text
/// box (see SpeakingOverlay.css). Longer chunks are shown as several captions.
const CAPTION_MAX_CHARS: usize = 140;

/// Splits a chunk into captions that fit the overlay, breaking between words
/// into captions of similar length.
fn caption_pages(text: &str) -> Vec<String> {
    let total = text.chars().count();
    let target = total.div_ceil(total.div_ceil(CAPTION_MAX_CHARS).max(1));
    let mut captions = Vec::new();
    let mut caption = String::new();
    for word in text.split_whitespace() {
        if !caption.is_empty() {
            caption.push(' ');
        }
        caption.push_str(word);
        if caption.chars().count() >= target {
            captions.push(std::mem::take(&mut caption));
        }
    }
    if !caption.is_empty() {
        captions.push(caption);
    }
    captions
}

/// How often the overlay follows playback.
const OVERLAY_TICK: Duration = Duration::from_millis(50);

#[cfg(test)]
mod tests {
    use super::{
        caption_at, caption_pages, catch_engine_panic, claim_request, engine_is_loaded,
        load_selected, lock_slot, preview_phrase, request_is_active,
        take_engine_for_active_request, CurrentRead, EnginePanicked, EngineSlot, LoadingGuard,
        Resume, Speech, TakeEngine, CAPTION_MAX_CHARS, FIRST_CHUNK_MAX_CHARS,
    };
    use crate::managers::playback::{Chunk, Playback, SentenceSkip};
    use crate::model_families::{kokoro, pokka, Voice, VoiceGender};
    use std::num::NonZero;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;
    use std::time::Duration;

    /// The text of each chunk, for a model that reads text of any length.
    fn split_for_playback(text: &str, lang: &str) -> Vec<String> {
        split_with_minimum(text, lang, 0)
    }

    fn split_with_minimum(text: &str, lang: &str, min_chars: usize) -> Vec<String> {
        super::split_for_playback(text, lang, min_chars)
            .into_iter()
            .map(|chunk| chunk.text)
            .collect()
    }

    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace().collect()
    }

    #[test]
    fn speaks_one_sentence_per_chunk() {
        let chunks = split_for_playback("First sentence. Second sentence? Third!", "en");
        assert_eq!(chunks, ["First sentence.", "Second sentence?", "Third!"]);
    }

    #[test]
    fn joins_sentences_shorter_than_the_models_minimum() {
        let split = |text, language| split_with_minimum(text, language, 12);
        assert_eq!(
            split("Yes. I read it. It was a good book. Wow!", "en"),
            ["Yes. I read it.", "It was a good book. Wow!"]
        );
        assert_eq!(
            split("네.\n\n오늘 기분이 어떠세요?", "ko"),
            ["네. 오늘 기분이 어떠세요?"]
        );
        assert_eq!(
            split("早上好。你今天怎么样？", "zh"),
            ["早上好。你今天怎么样？"]
        );
        assert_eq!(split("Yes.", "en"), ["Yes."]);
    }

    #[test]
    fn a_short_paragraph_in_a_long_text_keeps_its_space() {
        // sentencex drops the break between two parts of a text over 10 KB.
        let paragraph = "This sentence fills the long text. ".repeat(290);
        let text = format!("{}\n\nYes.\n\n{}", paragraph.trim(), paragraph.trim());
        let chunks = split_with_minimum(&text, "en", 12);
        assert!(chunks.contains(&"Yes. This sentence fills the long text.".to_string()));
    }

    #[test]
    fn clauses_shorter_than_the_models_minimum_stay_in_their_sentence() {
        for text in [
            format!("However, {}ends here.", "word ".repeat(18)),
            format!("{}is here, he said.", "word ".repeat(14)),
        ] {
            assert_eq!(split_for_playback(&text, "en").len(), 2, "{text}");
            assert_eq!(split_with_minimum(&text, "en", 12), [text.as_str()]);
        }
        // An earlier boundary is used if the last one leaves too little.
        let text = format!(
            "A first clause of the text, {}here, he said.",
            "word ".repeat(9)
        );
        assert_eq!(
            split_with_minimum(&text, "en", 12)[0],
            "A first clause of the text,"
        );
    }

    #[test]
    fn keeps_abbreviations_and_numbers_inside_sentences() {
        let chunks = split_for_playback(
            "Dr. Smith paid $3.50 for it! Then he left at 7 p.m. on Jan. 5.",
            "en",
        );
        assert_eq!(
            chunks,
            [
                "Dr. Smith paid $3.50 for it!",
                "Then he left at 7 p.m. on Jan. 5."
            ]
        );
    }

    #[test]
    fn splits_cjk_and_hindi_sentences() {
        assert_eq!(
            split_for_playback("政府宣布了新的经济措施。明年开始实施！", "zh"),
            ["政府宣布了新的经济措施。", "明年开始实施！"]
        );
        assert_eq!(
            split_for_playback("सरकार ने घोषणा की। यह अच्छा है।", "hi").len(),
            2
        );
    }

    #[test]
    fn splits_sentences_of_other_scripts() {
        for (language, text) in [
            ("ar", "كيف حالك اليوم؟ صباح الخير يا صديقي."),
            ("fa", "امروز حال شما چطور است؟ صبح بخیر دوست من."),
            ("ur", "صبح بخیر میرے دوست۔ آج آپ کیسے ہیں؟"),
            ("bn", "সুপ্রভাত আমার বন্ধু। আজ আপনি কেমন আছেন?"),
            (
                "ja",
                "今日はとても天気がいいですね。公園まで散歩に行きませんか？",
            ),
            (
                "ko",
                "오늘은 날씨가 정말 좋습니다. 공원으로 산책하러 가실래요?",
            ),
            ("uk", "Доброго ранку, друже. Як у тебе справи?"),
        ] {
            assert_eq!(split_for_playback(text, language).len(), 2, "{language}");
        }
    }

    #[test]
    fn splits_long_arabic_script_sentences_at_their_clauses() {
        let text = format!(
            "{}، {}",
            "كلمة ".repeat(12).trim(),
            "كلمة ".repeat(12).trim()
        );
        assert_eq!(split_for_playback(&text, "ar").len(), 2);
    }

    #[test]
    fn splits_long_thai_text_at_its_spaces() {
        let phrase = "ยามเช้าอากาศเย็นสบาย";
        let text = [phrase; 20].join(" ");
        let chunks = split_for_playback(&text, "th");
        assert!(chunks.len() > 1);
        assert!(chunks[0].chars().count() <= FIRST_CHUNK_MAX_CHARS);
        assert_eq!(chunks.join(" "), text);
        assert!(chunks.iter().all(|chunk| chunk.ends_with(phrase)));
    }

    #[test]
    fn long_first_sentence_splits_at_its_last_clause_within_budget() {
        let text = "I am a computer architect and SoC designer, working across architecture, \
                    systems, and VLSI design for emerging AI workloads.";
        let chunks = split_for_playback(text, "en");
        assert!(chunks.len() > 1);
        assert!(chunks[0].chars().count() <= FIRST_CHUNK_MAX_CHARS);
        assert!(chunks[0].ends_with(','), "{:?}", chunks[0]);
        assert_eq!(words(&chunks.join(" ")), words(text));
    }

    #[test]
    fn later_chunks_grow_with_the_text_queued_before_them() {
        let text = format!(
            "Hi there. {}",
            "This clause has some words, and so does this one, ".repeat(8) + "the end."
        );
        let chunks = split_for_playback(&text, "en");
        let mut queued = 0;
        for chunk in &chunks {
            let len = chunk.chars().count();
            assert!(len <= queued.max(FIRST_CHUNK_MAX_CHARS), "{chunk:?}");
            queued += len;
        }
        assert_eq!(words(&chunks.join(" ")), words(&text));
    }

    #[test]
    fn does_not_split_inside_numbers_or_times() {
        let text = format!(
            "{} 3,5 and 10:30 {}.",
            "word ".repeat(15),
            "word ".repeat(15)
        );
        for chunk in split_for_playback(&text, "en") {
            assert!(
                !chunk.ends_with("3,") && !chunk.ends_with("10:"),
                "{chunk:?}"
            );
        }
    }

    #[test]
    fn splits_cjk_clauses_without_spaces() {
        let text = format!("{}，{}。", "经".repeat(70), "济".repeat(30));
        let chunks = split_for_playback(&text, "zh");
        assert_eq!(chunks[0], format!("{}，", "经".repeat(70)));
    }

    #[test]
    fn empty_or_whitespace_text_yields_no_chunks() {
        assert!(split_for_playback("", "en").is_empty());
        assert!(split_for_playback("   \n\t ", "en").is_empty());
    }

    /// Models the single-engine pipeline: chunks are synthesized one after
    /// another while earlier ones play, audio length is proportional to chunk
    /// length, and synthesis takes `rtf` times the audio length. Returns total
    /// seconds the player waits for a chunk after playback has started.
    fn simulated_playback_stall_secs(chunks: &[String], rtf: f32) -> f32 {
        const AUDIO_SECS_PER_CHAR: f32 = 0.072;
        let mut synth_done = 0.0_f32;
        let ready_at: Vec<f32> = chunks
            .iter()
            .map(|chunk| {
                synth_done += rtf * chunk.len() as f32 * AUDIO_SECS_PER_CHAR;
                synth_done
            })
            .collect();
        let mut playhead = ready_at[0];
        let mut stall = 0.0;
        for (chunk, ready) in chunks.iter().zip(ready_at) {
            if ready > playhead {
                stall += ready - playhead;
                playhead = ready;
            }
            playhead += chunk.len() as f32 * AUDIO_SECS_PER_CHAR;
        }
        stall
    }

    // Text and timings from the issue #1 / #7 repro: Kokoro ran at rtf ~0.8-0.9,
    // and the 180-char third chunk left a ~3s silence.
    const MULTI_PARAGRAPH_TEXT: &str = "The first paragraph is short, but it has commas, semicolons; and a question? It also ends with a period.

The second paragraph keeps going, with more clauses, more commas, and more pauses, so that the text is split into many segments before phonemization.

Finally, the third paragraph closes the test. If you can hear this sentence, playback reached the end!";

    #[test]
    fn multi_paragraph_playback_does_not_stall_at_near_realtime_synthesis() {
        let chunks = split_for_playback(MULTI_PARAGRAPH_TEXT, "en");
        assert_eq!(words(&chunks.join(" ")), words(MULTI_PARAGRAPH_TEXT));
        for rtf in [0.3, 0.4, 0.5] {
            let stall = simulated_playback_stall_secs(&chunks, rtf);
            assert!(
                stall < 0.25,
                "rtf={rtf}: player stalled {stall:.2}s with chunks {chunks:?}"
            );
        }
    }

    #[test]
    fn long_text_playback_does_not_stall_at_near_realtime_synthesis() {
        let text = MULTI_PARAGRAPH_TEXT.repeat(6);
        let chunks = split_for_playback(&text, "en");
        for rtf in [0.3, 0.4, 0.5] {
            let stall = simulated_playback_stall_secs(&chunks, rtf);
            assert!(stall < 0.25, "rtf={rtf}: player stalled {stall:.2}s");
        }
    }

    #[test]
    fn request_active_check_requires_matching_generation_and_request() {
        let generation = Arc::new(AtomicU64::new(11));
        let active_request = Arc::new(AtomicU64::new(11));
        assert!(request_is_active(&generation, &active_request, 11));

        generation.store(12, Ordering::SeqCst);
        assert!(!request_is_active(&generation, &active_request, 11));

        generation.store(11, Ordering::SeqCst);
        active_request.store(0, Ordering::SeqCst);
        assert!(!request_is_active(&generation, &active_request, 11));
    }

    #[test]
    fn claims_a_request_only_when_idle() {
        let generation = Arc::new(AtomicU64::new(4));
        let active_request = Arc::new(AtomicU64::new(0));

        assert_eq!(claim_request(&generation, &active_request), Some(5));
        assert!(request_is_active(&generation, &active_request, 5));

        // A second claim leaves the active request running.
        assert_eq!(claim_request(&generation, &active_request), None);
        assert!(request_is_active(&generation, &active_request, 5));
    }

    fn stand_in_voice() -> Voice {
        Voice {
            id: "af_heart".to_string(),
            name: "Heart".to_string(),
            language: "en-US".to_string(),
            gender: Some(VoiceGender::Female),
            is_cloned: false,
        }
    }

    /// A slot with a loaded stand-in engine and one voice.
    fn loaded_slot(engine: &'static str) -> EngineSlot<&'static str> {
        let mut slot = EngineSlot::new();
        slot.load(engine, vec![stand_in_voice()], engine.to_string());
        slot
    }

    #[test]
    fn engine_take_aborts_when_request_is_cancelled() {
        // The engine is in use by another request, so take_engine keeps
        // polling until the request is cancelled.
        let mut slot = loaded_slot("engine");
        let _in_use = slot.take().expect("engine should be free");
        let engine_slot = Arc::new(Mutex::new(slot));
        let generation = Arc::new(AtomicU64::new(5));
        let active_request = Arc::new(AtomicU64::new(5));

        let engine_slot_for_worker = Arc::clone(&engine_slot);
        let generation_for_worker = Arc::clone(&generation);
        let active_request_for_worker = Arc::clone(&active_request);
        let worker = thread::spawn(move || {
            matches!(
                take_engine_for_active_request(
                    &engine_slot_for_worker,
                    &generation_for_worker,
                    &active_request_for_worker,
                    5,
                ),
                TakeEngine::Cancelled
            )
        });

        thread::sleep(Duration::from_millis(10));
        generation.store(6, Ordering::SeqCst);
        active_request.store(0, Ordering::SeqCst);

        assert!(
            worker.join().expect("worker thread should join"),
            "take_engine should abort when request is cancelled"
        );
    }

    #[test]
    fn engine_take_waits_for_the_engine_in_use() {
        let mut slot = loaded_slot("engine");
        let (engine, epoch) = slot.take().expect("engine should be free");
        let engine_slot = Arc::new(Mutex::new(slot));
        let generation = Arc::new(AtomicU64::new(5));
        let active_request = Arc::new(AtomicU64::new(5));

        let engine_slot_for_worker = Arc::clone(&engine_slot);
        let worker = thread::spawn(move || {
            matches!(
                take_engine_for_active_request(
                    &engine_slot_for_worker,
                    &generation,
                    &active_request,
                    5
                ),
                TakeEngine::Taken("engine", _)
            )
        });

        thread::sleep(Duration::from_millis(10));
        assert!(engine_slot.lock().unwrap().give_back(engine, epoch));

        assert!(
            worker.join().expect("worker thread should join"),
            "take_engine should get the engine once it is given back"
        );
    }

    #[test]
    fn engine_take_stops_when_the_model_is_unloaded() {
        let engine_slot = Mutex::new(EngineSlot::<&str>::new());
        let generation = Arc::new(AtomicU64::new(5));
        let active_request = Arc::new(AtomicU64::new(5));

        assert!(matches!(
            take_engine_for_active_request(&engine_slot, &generation, &active_request, 5),
            TakeEngine::Unloaded
        ));
    }

    #[test]
    fn engine_slot_take_and_give_back() {
        let mut slot = loaded_slot("engine");
        let (engine, epoch) = slot.take().expect("engine should be free");
        assert!(slot.take().is_none(), "engine in use can't be taken twice");
        assert!(slot.give_back(engine, epoch));
        assert!(
            slot.take().is_some(),
            "engine is free again after give_back"
        );
    }

    #[test]
    fn engine_in_use_still_counts_as_loaded_with_its_voices() {
        let slot = Mutex::new(loaded_slot("engine"));
        let _in_use = slot.lock().unwrap().take().expect("engine should be free");

        assert!(engine_is_loaded(&slot));
        assert_eq!(lock_slot(&slot).voices, vec![stand_in_voice()]);
    }

    #[test]
    fn unloading_while_in_use_drops_the_engine_on_give_back() {
        let mut slot = loaded_slot("engine");
        let (engine, epoch) = slot.take().expect("engine should be free");

        slot.unload();

        assert!(!slot.is_loaded());
        assert!(!slot.give_back(engine, epoch));
        assert!(
            !slot.is_loaded(),
            "a returned engine must not undo an unload"
        );
        assert!(slot.voices.is_empty());
    }

    #[test]
    fn reloading_while_in_use_keeps_the_new_engine() {
        let mut slot = loaded_slot("old");
        let (old, old_epoch) = slot.take().expect("old engine should be free");

        slot.unload();
        slot.load("new", vec![stand_in_voice()], "new".to_string());
        // A new request takes the new engine before the old one comes back.
        let (new, new_epoch) = slot.take().expect("new engine should be free");

        assert!(!slot.give_back(old, old_epoch), "stale engine is dropped");
        assert!(slot.take().is_none(), "new engine is still in use");
        assert!(slot.give_back(new, new_epoch));
        assert!(matches!(slot.take(), Some(("new", _))));
    }

    #[test]
    fn a_panic_while_loading_wakes_waiting_requests() {
        let is_loading = Arc::new(Mutex::new(false));
        let condvar = Arc::new(Condvar::new());
        let loading_guard =
            LoadingGuard::start(&is_loading, &condvar, || false).expect("nothing is loading");

        // The lock is held until the wait starts, so the guard can't clear the
        // flag before then.
        let loading = is_loading.lock().unwrap();
        let loader = thread::spawn(move || {
            let _loading_guard = loading_guard;
            panic!("loader bug");
        });
        let (loading, wait) = condvar
            .wait_timeout_while(loading, Duration::from_secs(5), |loading| *loading)
            .unwrap();

        assert!(!wait.timed_out(), "the waiting request should be woken");
        assert!(!*loading);
        assert!(loader.join().is_err());
    }

    /// Stands in for the app: the saved selection, the loaded model and the
    /// loading flag.
    #[derive(Clone, Default)]
    struct FakeApp {
        selected: Arc<Mutex<String>>,
        loaded: Arc<Mutex<Option<String>>>,
        is_loading: Arc<Mutex<bool>>,
        condvar: Arc<Condvar>,
    }

    impl FakeApp {
        fn select(&self, model_id: &str) {
            *self.selected.lock().unwrap() = model_id.to_string();
        }

        fn selected(&self) -> String {
            self.selected.lock().unwrap().clone()
        }

        fn loaded(&self) -> Option<String> {
            self.loaded.lock().unwrap().clone()
        }

        fn start(&self) -> Option<LoadingGuard> {
            LoadingGuard::start(&self.is_loading, &self.condvar, || {
                self.loaded() == Some(self.selected())
            })
        }

        /// Loads the selection, calling `during_load` with each model's id.
        /// The outcome of `during_load` is the outcome of that load.
        fn load(
            &self,
            guard: LoadingGuard,
            during_load: impl Fn(&str) -> Result<(), String>,
        ) -> Result<(), String> {
            load_selected(
                guard,
                || self.selected(),
                during_load,
                |model_id, outcome| {
                    outcome?;
                    *self.loaded.lock().unwrap() = Some(model_id.to_string());
                    Ok(())
                },
            )
        }
    }

    #[test]
    fn an_undisturbed_load_runs_once() {
        let app = FakeApp::default();
        app.select("a");
        let loads = Mutex::new(Vec::new());

        let outcome = app.load(app.start().expect("nothing is loading"), |id| {
            loads.lock().unwrap().push(id.to_string());
            Ok(())
        });

        assert_eq!(outcome, Ok(()));
        assert_eq!(*loads.lock().unwrap(), ["a"]);
        assert_eq!(app.loaded().as_deref(), Some("a"));
        assert!(!*app.is_loading.lock().unwrap());
        assert!(app.start().is_none(), "the selected model is loaded");
    }

    #[test]
    fn switching_during_a_load_installs_only_the_new_model() {
        let app = FakeApp::default();
        app.select("a");

        let outcome = app.load(app.start().expect("nothing is loading"), |id| {
            assert_eq!(app.loaded(), None, "the old selection isn't installed");
            if id == "a" {
                app.select("b");
                assert!(app.start().is_none(), "the running load handles the switch");
            }
            Ok(())
        });

        assert_eq!(outcome, Ok(()));
        assert_eq!(app.loaded().as_deref(), Some("b"));
    }

    #[test]
    fn a_failed_load_of_the_old_selection_is_not_reported() {
        let app = FakeApp::default();
        app.select("a");

        let outcome = app.load(app.start().expect("nothing is loading"), |id| {
            if id == "a" {
                app.select("b");
                return Err("a is broken".to_string());
            }
            Ok(())
        });

        assert_eq!(outcome, Ok(()));
        assert_eq!(app.loaded().as_deref(), Some("b"));
    }

    #[test]
    fn a_failed_load_is_reported_and_can_be_retried() {
        let app = FakeApp::default();
        app.select("a");

        let outcome = app.load(app.start().expect("nothing is loading"), |_| {
            Err("a is broken".to_string())
        });

        assert_eq!(outcome, Err("a is broken".to_string()));
        assert_eq!(app.loaded(), None);
        assert!(app.start().is_some(), "a failed load can be retried");
    }

    #[test]
    fn a_finished_guard_does_not_end_the_next_load() {
        let app = FakeApp::default();
        app.select("a");
        let mut first = app.start().expect("nothing is loading");
        first.finish_with(|| Some(()));

        let _second = app.start().expect("the first load finished");
        drop(first);

        assert!(
            *app.is_loading.lock().unwrap(),
            "the second load still runs"
        );
    }

    #[test]
    fn the_last_of_many_quick_switches_ends_up_loaded() {
        for round in 0..200 {
            let app = FakeApp::default();
            let mut loaders = Vec::new();
            for switch in 0..20 {
                app.select(&format!("{round}-{switch}"));
                if let Some(guard) = app.start() {
                    let app = app.clone();
                    loaders.push(thread::spawn(move || app.load(guard, |_| Ok(()))));
                }
                // Lets switches land at different points of a load.
                for _ in 0..(round % 7) * switch {
                    thread::yield_now();
                }
            }
            for loader in loaders {
                assert_eq!(loader.join().expect("loader should not panic"), Ok(()));
            }
            assert_eq!(app.loaded(), Some(app.selected()));
        }
    }

    #[test]
    fn engine_call_without_a_panic_returns_its_result() {
        assert!(matches!(catch_engine_panic(|| "audio"), Ok("audio")));
    }

    #[test]
    fn engine_panic_is_caught_and_drops_the_engine() {
        let engine = Arc::new(());
        let engine_in_call = Arc::clone(&engine);

        let outcome = catch_engine_panic(move || {
            let _engine = engine_in_call;
            panic!("engine bug");
        });

        assert!(matches!(outcome, Err(EnginePanicked)));
        assert_eq!(Arc::strong_count(&engine), 1, "the engine is dropped");
    }

    #[test]
    fn losing_the_engine_unloads_the_model_so_it_can_load_again() {
        let mut slot = loaded_slot("engine");
        let (_lost, epoch) = slot.take().expect("engine should be free");

        assert!(slot.unload_lost_engine(epoch));
        assert!(!slot.is_loaded());
        assert_eq!(slot.model_id, None);

        slot.load("new", vec![stand_in_voice()], "new".to_string());
        assert!(matches!(slot.take(), Some(("new", _))));
    }

    #[test]
    fn the_model_id_stays_while_a_request_synthesizes() {
        let mut slot = loaded_slot("engine");
        let _in_use = slot.take().expect("engine should be free");
        assert_eq!(slot.model_id.as_deref(), Some("engine"));

        slot.unload();
        assert_eq!(slot.model_id, None);
    }

    #[test]
    fn losing_a_stale_engine_keeps_the_new_model() {
        let mut slot = loaded_slot("old");
        let (_lost, old_epoch) = slot.take().expect("old engine should be free");
        slot.unload();
        slot.load("new", vec![stand_in_voice()], "new".to_string());
        let (new, new_epoch) = slot.take().expect("new engine should be free");

        assert!(!slot.unload_lost_engine(old_epoch));
        assert_eq!(slot.model_id.as_deref(), Some("new"));
        assert!(slot.give_back(new, new_epoch));
    }

    fn sentences(texts: &[&str]) -> Vec<Chunk> {
        let chunk = |text: &&str| Chunk {
            text: text.to_string(),
            starts_sentence: true,
        };
        texts.iter().map(chunk).collect()
    }

    fn text_from(resume: Option<Resume>) -> Speech {
        Speech::Text {
            text: "First. Second. Third.".to_string(),
            resume,
        }
    }

    #[test]
    fn a_restart_reads_from_the_sentence_playing_now_and_keeps_the_ones_before() {
        let chunks = sentences(&["First.", "Second.", "Third."]);
        let (mixer, _device) = rodio::mixer::mixer(NonZero::<u16>::MIN, NonZero::<u32>::MIN);
        let playback = Arc::new(Playback::new(&mixer, chunks.clone(), 0));
        let read = CurrentRead {
            request_id: 1,
            speech: text_from(None),
            playback: Some(Arc::clone(&playback)),
        };
        let rest_from = |start| {
            Some(text_from(Some(Resume {
                chunks: chunks.clone(),
                start,
            })))
        };
        assert_eq!(read.rest(), rest_from(0));
        playback.skip(SentenceSkip::Next);
        assert_eq!(read.rest(), rest_from(1));
    }

    #[test]
    fn a_restart_before_the_text_is_split_keeps_where_it_starts() {
        let resumed = text_from(Some(Resume {
            chunks: sentences(&["First.", "Second."]),
            start: 1,
        }));
        for speech in [text_from(None), resumed] {
            let read = CurrentRead {
                request_id: 1,
                speech: speech.clone(),
                playback: None,
            };
            assert_eq!(read.rest(), Some(speech));
        }
    }

    #[test]
    fn a_voice_preview_is_not_restarted() {
        let read = CurrentRead {
            request_id: 1,
            speech: Speech::VoicePreview(None),
            playback: None,
        };
        assert_eq!(read.rest(), None);
    }

    #[test]
    fn a_restart_splits_the_rest_again_and_keeps_its_sentences() {
        let clause = "this clause has some words, and so does this one, ".repeat(4);
        let text = format!("Hi. Well, {clause}the end. Bye.");
        let chunks = super::split_for_playback(&text, "en", 0);
        let start = 2;
        assert!(!chunks[start].starts_sentence, "{chunks:?}");

        let resumed = Resume {
            chunks: chunks.clone(),
            start,
        }
        .split_again("en", 0);

        assert_eq!(resumed.start, start);
        assert_eq!(resumed.chunks[..start], chunks[..start]);
        assert!(resumed.chunks[start].text.chars().count() <= FIRST_CHUNK_MAX_CHARS);
        let texts = |chunks: &[Chunk]| {
            let texts: Vec<_> = chunks.iter().map(|c| c.text.clone()).collect();
            texts.join(" ")
        };
        assert_eq!(texts(&resumed.chunks), texts(&chunks));
        let sentence_starts = |chunks: &[Chunk]| -> Vec<String> {
            let starts = chunks.iter().filter(|chunk| chunk.starts_sentence);
            let first_word = |c: &Chunk| words(&c.text)[0].to_string();
            starts.map(first_word).collect()
        };
        assert_eq!(sentence_starts(&resumed.chunks), ["Hi.", "Well,", "Bye."]);
    }

    #[test]
    fn a_sentence_joined_to_the_end_of_another_can_still_be_skipped_to() {
        let chunk = |text: &str, starts_sentence| Chunk {
            text: text.to_string(),
            starts_sentence,
        };
        let first = chunk("This sentence was split,", true);
        // The user switches to a model with a minimum during "he said."
        let resumed = Resume {
            chunks: vec![
                first.clone(),
                chunk("he said.", false),
                chunk("Goodbye to everyone.", true),
            ],
            start: 1,
        }
        .split_again("en", 12);
        assert_eq!(
            resumed.chunks,
            [first, chunk("he said. Goodbye to everyone.", true)]
        );
    }

    #[test]
    fn captions_follow_the_progress_through_a_chunk() {
        let numbers: Vec<String> = (100..170).map(|n| n.to_string()).collect();
        let text = numbers.join(" ");
        let captions = caption_pages(&text);
        assert_eq!(captions.len(), 2);
        assert_eq!(caption_at(&text, 0.0), captions[0]);
        assert_eq!(caption_at(&text, 0.45), captions[0]);
        assert_eq!(caption_at(&text, 0.55), captions[1]);
        assert_eq!(caption_at(&text, 1.0), captions[1]);
        assert_eq!(caption_at("One caption.", 1.0), "One caption.");
    }

    #[test]
    fn previews_speak_the_language_of_each_voice() {
        let pokka_voices = pokka::VOICES.iter().chain(pokka::FULL_MODEL_VOICES);
        let languages: std::collections::HashSet<String> = kokoro::supported_languages()
            .into_iter()
            .chain(pokka_voices.map(|voice| voice.language.to_string()))
            .map(|tag| crate::model_families::primary_language(&tag))
            .collect();
        for language in &languages {
            let is_english = preview_phrase(language) == preview_phrase("en");
            assert_eq!(is_english, language == "en", "{language}");
        }
    }

    #[test]
    fn short_chunk_is_one_caption() {
        assert_eq!(caption_pages("Hello there."), vec!["Hello there."]);
    }

    #[test]
    fn long_chunk_splits_into_similar_captions_between_words() {
        let text = "Before that, I studied computer science at UC Berkeley, where I \
                    co-authored GEPA, an evolutionary algorithm that lets AI systems \
                    improve by reflecting on their own prior attempts at a task, without \
                    retraining model weights.";
        let captions = caption_pages(text);
        assert_eq!(
            captions.len(),
            text.chars().count().div_ceil(CAPTION_MAX_CHARS)
        );
        assert_eq!(captions.join(" "), text);
        let longest_word = text
            .split_whitespace()
            .map(|w| w.chars().count())
            .max()
            .unwrap();
        for caption in &captions {
            assert!(caption.chars().count() <= CAPTION_MAX_CHARS + longest_word);
        }
    }
}
