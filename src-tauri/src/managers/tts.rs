use crate::model_families::{
    self, choose_voice, primary_language, LoadContext, SpeechEngine, Voice,
};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait};
use log::{debug, error, info};
use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player};
use serde::Serialize;
use std::cell::Cell;
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};

use crate::managers::history::HistoryManager;
use crate::managers::model::ModelManager;
use crate::overlay::{
    hide_speaking_overlay, show_overlay_caption, show_processing_overlay, show_speaking_overlay,
};
use crate::settings::{get_settings, ModelUnloadTimeout};
use crate::text_normalization::normalize_text_for_tts;

const ENGINE_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(2);
/// Number of samples to crossfade between text-level chunks (10ms @ 24kHz).
/// Matches the crossfade length the Kokoro model uses between its sub-chunks
/// (`model_families/kokoro/model.rs`).
const CROSSFADE_SAMPLES: usize = 240;

#[derive(Clone, Debug, Serialize)]
pub struct ModelStateEvent {
    pub event_type: String,
    pub error: Option<String>,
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

struct ActiveSink {
    request_id: u64,
    sink: Arc<Player>,
}

pub struct TTSManager {
    engine: SharedEngineSlot,
    app_handle: AppHandle,
    model_manager: Arc<ModelManager>,
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
    generation: Arc<AtomicU64>,
    active_request: Arc<AtomicU64>,
    lifecycle_state: Arc<AtomicU8>,
    current_sink: Arc<Mutex<Option<ActiveSink>>>,
    current_read: Arc<Mutex<Option<CurrentRead>>>,
    last_activity: Arc<AtomicU64>,
    shutdown_signal: Arc<AtomicBool>,
    espeak_ng_path: Option<PathBuf>,
    espeak_ng_data_path: Option<PathBuf>,
}

/// The text of a read, and whether it is already normalized for speech.
/// Normalizing twice can change the text, for example by reading a code span
/// kept as text the first time as an HTML tag the second time.
#[derive(Debug, Clone, PartialEq)]
enum SpeechText {
    Raw(String),
    Normalized(String),
}

impl SpeechText {
    fn as_str(&self) -> &str {
        match self {
            SpeechText::Raw(text) | SpeechText::Normalized(text) => text,
        }
    }

    fn normalized(&self) -> String {
        match self {
            SpeechText::Raw(text) => normalize_text_for_tts(text),
            SpeechText::Normalized(text) => text.clone(),
        }
    }
}

/// The text of the latest read and where its playback is, so a settings
/// change can restart the read from the sentence that is playing.
struct CurrentRead {
    request_id: u64,
    text: SpeechText,
    /// The sentences to play, once the text is split.
    chunks: Option<Arc<Vec<String>>>,
    /// Index in `chunks` of the sentence playing now.
    playing: Arc<AtomicUsize>,
}

impl CurrentRead {
    /// The text from the sentence playing now to the end, or all of it before
    /// the text is split.
    fn remaining_text(&self) -> SpeechText {
        match &self.chunks {
            Some(chunks) => {
                let playing = self.playing.load(Ordering::SeqCst).min(chunks.len());
                SpeechText::Normalized(chunks[playing..].join(" "))
            }
            None => self.text.clone(),
        }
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
        espeak_paths: (Option<PathBuf>, Option<PathBuf>),
    ) -> Result<Self> {
        let engine: SharedEngineSlot = Arc::new(Mutex::new(EngineSlot::new()));
        let is_loading = Arc::new(Mutex::new(false));
        let loading_condvar = Arc::new(Condvar::new());
        let generation = Arc::new(AtomicU64::new(0));
        let active_request = Arc::new(AtomicU64::new(0));
        let lifecycle_state = Arc::new(AtomicU8::new(TtsLifecycleState::Idle as u8));
        let current_sink = Arc::new(Mutex::new(None));
        let last_activity = Arc::new(AtomicU64::new(now_ms()));
        let shutdown_signal = Arc::new(AtomicBool::new(false));

        // Spawn idle watcher thread
        {
            let engine_clone = Arc::clone(&engine);
            let app_handle_clone = app_handle.clone();
            let last_activity_clone = Arc::clone(&last_activity);
            let shutdown_signal_clone = Arc::clone(&shutdown_signal);
            let active_request_clone = Arc::clone(&active_request);

            thread::spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(10));

                    if shutdown_signal_clone.load(Ordering::Relaxed) {
                        break;
                    }

                    // Speech in progress counts as activity, so the timeout runs from when
                    // speech last ended and a long read is never unloaded partway through.
                    if active_request_clone.load(Ordering::SeqCst) != 0 {
                        last_activity_clone.store(now_ms(), Ordering::Relaxed);
                        continue;
                    }

                    let settings = get_settings(&app_handle_clone);
                    let timeout_seconds = settings.model_unload_timeout.to_seconds();

                    if let Some(limit_seconds) = timeout_seconds {
                        // Immediate unloading happens when playback finishes or is cancelled
                        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately {
                            continue;
                        }

                        let last = last_activity_clone.load(Ordering::Relaxed);
                        let now = now_ms();

                        if now.saturating_sub(last) > limit_seconds * 1000 {
                            // Checked and unloaded under one lock.
                            let unloaded = {
                                let mut slot = lock_slot(&engine_clone);
                                let was_loaded = slot.is_loaded();
                                slot.unload();
                                was_loaded
                            };
                            if unloaded {
                                emit_model_state(&app_handle_clone, "unloaded", None);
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
            is_loading,
            loading_condvar,
            generation,
            active_request,
            lifecycle_state,
            current_sink,
            current_read: Arc::new(Mutex::new(None)),
            last_activity,
            shutdown_signal,
            espeak_ng_path: espeak_paths.0,
            espeak_ng_data_path: espeak_paths.1,
        })
    }

    /// Begins a new TTS request when idle.
    /// If a request is already active, this toggles it off and returns `None`.
    pub fn begin_request_or_toggle_stop(&self) -> Option<u64> {
        if self.active_request.load(Ordering::SeqCst) != 0 {
            self.stop();
            return None;
        }
        self.begin_request()
    }

    /// Begins a new TTS request when idle.
    /// If a request is already active, this leaves it alone and returns `None`.
    fn begin_request(&self) -> Option<u64> {
        let request_id = claim_request(&self.generation, &self.active_request)?;
        self.set_lifecycle_state(TtsLifecycleState::Processing);
        Some(request_id)
    }

    pub fn is_request_active(&self, request_id: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == request_id
            && self.active_request.load(Ordering::SeqCst) == request_id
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
        self.transition_to_idle_and_stop_sink();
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
        self.transition_to_idle_and_stop_sink();
        debug!("TTS playback stopped");
    }

    /// Runs `apply`, which changes a setting such as the speed or the model.
    /// A read in progress stops first and then starts again from the sentence
    /// that was playing, so the change is heard at once.
    pub fn restart_read(&self, apply: impl FnOnce()) {
        let remaining = {
            let current_read = self.current_read.lock().unwrap_or_else(|p| p.into_inner());
            let active_request = self.active_request.load(Ordering::SeqCst);
            current_read
                .as_ref()
                .filter(|read| active_request != 0 && read.request_id == active_request)
                .map(CurrentRead::remaining_text)
                .filter(|text| !text.as_str().trim().is_empty())
        };
        let Some(text) = remaining else {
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
        self.speak_text(text, request_id);
    }

    pub fn is_model_loaded(&self) -> bool {
        engine_is_loaded(&self.engine)
    }

    /// Returns the selected model's voices.
    /// Triggers loading when needed and waits for the load cycle to finish.
    pub fn get_available_voices(&self) -> Result<Vec<Voice>> {
        if !self.is_model_loaded() {
            self.initiate_model_load();
            self.wait_for_pending_model_load()?;
        }

        if !engine_is_loaded(&self.engine) {
            return Err(anyhow!(
                "The speech model is not loaded. Install model files and try again."
            ));
        }

        let voices = loaded_voices(&self.engine);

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

    /// Pause/resume active speech.
    /// Returns `true` when playback is paused, `false` when resumed.
    pub fn toggle_pause(&self) -> Result<bool> {
        let sink_guard = lock_sink(&self.current_sink);
        let Some(active_sink) = sink_guard.as_ref() else {
            return Err(anyhow!("No active TTS playback"));
        };
        let player = &active_sink.sink;

        match self.current_lifecycle_state() {
            TtsLifecycleState::Speaking => {
                player.pause();
                self.set_lifecycle_state(TtsLifecycleState::Paused);
                Ok(true)
            }
            TtsLifecycleState::Paused => {
                player.play();
                self.set_lifecycle_state(TtsLifecycleState::Speaking);
                Ok(false)
            }
            _ => Err(anyhow!("TTS playback is not in a pausable state")),
        }
    }

    /// Synthesize and play for a previously-started request.
    pub fn speak(&self, text: String, request_id: u64) {
        self.speak_text(SpeechText::Raw(text), request_id);
    }

    fn speak_text(&self, text: SpeechText, request_id: u64) {
        // Record activity timestamp for idle watcher
        self.last_activity.store(now_ms(), Ordering::Relaxed);

        let engine = Arc::clone(&self.engine);
        let is_loading = Arc::clone(&self.is_loading);
        let condvar = Arc::clone(&self.loading_condvar);
        let generation = Arc::clone(&self.generation);
        let active_request = Arc::clone(&self.active_request);
        let lifecycle_state = Arc::clone(&self.lifecycle_state);
        let current_sink = Arc::clone(&self.current_sink);
        let app_handle = self.app_handle.clone();
        let current_read = Arc::clone(&self.current_read);
        let playing = Arc::new(AtomicUsize::new(0));
        {
            // Checked under the lock, so a stale request can't replace the
            // entry of a newer read. Whatever ended the request cleaned up.
            let mut current = current_read.lock().unwrap_or_else(|p| p.into_inner());
            if !request_is_active(&generation, &active_request, request_id) {
                debug!("Not starting request {request_id}, because it is no longer active");
                return;
            }
            *current = Some(CurrentRead {
                request_id,
                text: text.clone(),
                chunks: None,
                playing: Arc::clone(&playing),
            });
        }

        thread::spawn(move || {
            let started_at = Instant::now();

            // Ends this request with an error the user sees.
            let fail = |message: &str| {
                error!("{message}");
                if set_idle_and_cleanup_for_request(
                    &generation,
                    &active_request,
                    request_id,
                    &lifecycle_state,
                    &current_sink,
                    &app_handle,
                ) {
                    let _ = app_handle.emit("tts-error", message);
                }
            };

            {
                let mut loading = lock_loading(&is_loading);
                while *loading {
                    loading = condvar.wait(loading).unwrap_or_else(|p| p.into_inner());
                }
            }

            if !request_is_active(&generation, &active_request, request_id) {
                return;
            }

            if !engine_is_loaded(&engine) {
                // The loader has already reported why the model isn't loaded.
                set_idle_and_cleanup_for_request(
                    &generation,
                    &active_request,
                    request_id,
                    &lifecycle_state,
                    &current_sink,
                    &app_handle,
                );
                return;
            }

            let tts_settings = get_settings(&app_handle);
            let tts_speed = tts_settings.tts_speed;
            let normalized_text = text.normalized();

            debug!(
                "Prepared {} input chars into {} chars for TTS",
                text.as_str().len(),
                normalized_text.len()
            );

            let resolved_language: Option<String> = if tts_settings.selected_language == "auto" {
                tauri_plugin_os::locale().map(|l| l.replace('_', "-"))
            } else {
                Some(tts_settings.selected_language.clone())
            };
            let available_voices = loaded_voices(&engine);
            let saved_voice = tts_settings
                .selected_voices
                .get(&tts_settings.selected_model);
            let Some(voice) = choose_voice(
                &available_voices,
                saved_voice.map(String::as_str),
                resolved_language.as_deref(),
            ) else {
                fail("The speech model has no voices.");
                return;
            };

            let chunks = split_for_playback(&normalized_text, &primary_language(&voice.language));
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

            let player = Player::connect_new(stream.mixer());
            player.pause();
            let shared_sink = Arc::new(player);

            {
                let mut sink_guard = lock_sink(&current_sink);
                if !request_is_active(&generation, &active_request, request_id) {
                    return;
                }
                *sink_guard = Some(ActiveSink {
                    request_id,
                    sink: shared_sink.clone(),
                });
            }

            // Ends this request after a stop or a newer request replaced it.
            let abandon = || {
                shared_sink.stop();
                clear_active_request_if_owned(&active_request, request_id);
                clear_sink_if_owned_by_request(&current_sink, request_id);
            };

            if !engine_is_loaded(&engine) {
                fail("The speech model is not loaded. Install model files and try again.");
                return;
            }

            let chunks = Arc::new(chunks);
            if let Some(read) = current_read
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_mut()
                .filter(|read| read.request_id == request_id)
            {
                read.chunks = Some(Arc::clone(&chunks));
            }
            let total_chunks = chunks.len();
            let total_chars: usize = chunks.iter().map(|c| c.len()).sum();
            let mut total_synth_secs = 0.0_f32;
            let mut started_playback = false;
            let mut buffered_seconds = 0.0_f32;
            let mut total_audio_seconds = 0.0_f32;
            debug!(
                "TTS split into {} chunks ({} chars) (voice={})",
                total_chunks, total_chars, voice.id
            );

            let mut collected_samples: Vec<f32> = Vec::new();
            let mut collected_sample_rate: u32 = 24000;
            let mut crossfade_tail: Option<Vec<f32>> = None;
            // Sends each chunk to the overlay updater thread as it is
            // appended to the audio sink.
            let (chunk_tx, chunk_rx) = mpsc::channel::<ChunkPlayback>();
            let mut chunk_rx = Some(chunk_rx);

            for (chunk_index, chunk) in chunks.iter().enumerate() {
                if !request_is_active(&generation, &active_request, request_id) {
                    abandon();
                    return;
                }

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
                    let result = speech_engine.synthesize(chunk, &voice.id, tts_speed);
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

                if synthesis.samples.is_empty() {
                    continue;
                }

                let chunk_audio_seconds =
                    synthesis.samples.len() as f32 / synthesis.sample_rate as f32;
                total_audio_seconds += chunk_audio_seconds;
                buffered_seconds += chunk_audio_seconds;
                collected_sample_rate = synthesis.sample_rate;
                collected_samples.extend_from_slice(&synthesis.samples);

                // Crossfade with the previous chunk's tail to eliminate clicks
                // at chunk boundaries (10ms @ 24kHz = 240 samples).
                let mut samples = synthesis.samples;
                if let Some(prev_tail) = crossfade_tail.take() {
                    apply_crossfade(&prev_tail, &mut samples);
                }
                // Hold back the last CROSSFADE_SAMPLES for blending with the next chunk
                if samples.len() > CROSSFADE_SAMPLES {
                    let split = samples.len() - CROSSFADE_SAMPLES;
                    crossfade_tail = Some(samples[split..].to_vec());
                    samples.truncate(split);
                }
                // Use the post-trim sample count (what's actually appended to
                // the sink now) rather than chunk_audio_seconds (pre-trim) so
                // the overlay updater's timing doesn't drift ahead
                // of real playback by CROSSFADE_SAMPLES on every chunk.
                let appended_audio_seconds = samples.len() as f32 / synthesis.sample_rate as f32;
                shared_sink.append(SamplesBuffer::new(
                    NonZero::new(1u16).unwrap(),
                    NonZero::new(synthesis.sample_rate).unwrap(),
                    samples,
                ));
                // Feed the overlay updater thread so it can follow this
                // chunk's playback.
                let _ = chunk_tx.send(ChunkPlayback {
                    index: chunk_index,
                    duration_secs: appended_audio_seconds,
                });

                if !started_playback {
                    if !request_is_active(&generation, &active_request, request_id) {
                        abandon();
                        return;
                    }
                    started_playback = true;
                    lifecycle_state.store(TtsLifecycleState::Speaking as u8, Ordering::SeqCst);
                    let first_caption = chunks
                        .first()
                        .and_then(|chunk| caption_pages(chunk).into_iter().next());
                    show_speaking_overlay(&app_handle, first_caption);
                    crate::shortcut::register_play_pause_shortcut(&app_handle);
                    shared_sink.play();

                    // Spawn the overlay updater: follows playback to show
                    // captions, pausing with playback.
                    if let Some(rx) = chunk_rx.take() {
                        let overlay_chunks = Arc::clone(&chunks);
                        let overlay_lifecycle = Arc::clone(&lifecycle_state);
                        let overlay_generation = Arc::clone(&generation);
                        let overlay_app = app_handle.clone();
                        let playing = Arc::clone(&playing);
                        thread::spawn(move || {
                            overlay_updater(
                                rx,
                                &overlay_chunks,
                                &playing,
                                &overlay_lifecycle,
                                &overlay_generation,
                                request_id,
                                &overlay_app,
                            );
                        });
                    }

                    let overall_rtf = total_synth_secs / buffered_seconds.max(0.001);
                    info!(
                        "TTS playback started in {}ms (buffered={:.2}s, rtf={:.2}, chunks={}/{})",
                        started_at.elapsed().as_millis(),
                        buffered_seconds,
                        overall_rtf,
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

            // Drop the sender so the overlay updater thread knows no more chunks are coming.
            drop(chunk_tx);

            // Flush any held-back crossfade tail from the final chunk
            if let Some(tail) = crossfade_tail.take() {
                shared_sink.append(SamplesBuffer::new(
                    NonZero::new(1u16).unwrap(),
                    NonZero::new(collected_sample_rate).unwrap(),
                    tail,
                ));
            }

            if !started_playback {
                fail("TTS generated empty audio output.");
                return;
            }

            while !shared_sink.empty() {
                if !request_is_active(&generation, &active_request, request_id) {
                    abandon();
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }

            if request_is_active(&generation, &active_request, request_id) {
                clear_active_request_if_owned(&active_request, request_id);
                lifecycle_state.store(TtsLifecycleState::Idle as u8, Ordering::SeqCst);
                clear_sink_if_owned_by_request(&current_sink, request_id);
                end_speech_ui(&app_handle);
                info!(
                    "TTS playback finished in {}ms ({:.2}s audio)",
                    started_at.elapsed().as_millis(),
                    total_audio_seconds
                );

                // Save to history, unless its database couldn't be opened.
                if !collected_samples.is_empty() {
                    if let Some(history_manager) = app_handle.try_state::<Arc<HistoryManager>>() {
                        if let Err(e) = history_manager.save_synthesis(
                            collected_samples,
                            text.as_str().to_string(),
                            collected_sample_rate,
                        ) {
                            error!("Failed to save TTS history entry: {}", e);
                        }
                    }
                }

                if let Some(manager) = app_handle.try_state::<Arc<TTSManager>>() {
                    manager.maybe_unload_immediately("playback");
                }
            } else {
                clear_active_request_if_owned(&active_request, request_id);
                clear_sink_if_owned_by_request(&current_sink, request_id);
            }
        });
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

    fn transition_to_idle_and_stop_sink(&self) {
        self.active_request.store(0, Ordering::SeqCst);
        self.set_lifecycle_state(TtsLifecycleState::Idle);

        if let Some(active_sink) = lock_sink(&self.current_sink).take() {
            active_sink.sink.stop();
        }

        end_speech_ui(&self.app_handle);
    }

    fn wait_for_pending_model_load(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut loading = self.is_loading.lock().unwrap_or_else(|p| p.into_inner());
        while *loading {
            let now = Instant::now();
            if now >= deadline {
                return Err(anyhow!(
                    "Timed out while waiting for the speech model to load."
                ));
            }

            let remaining = deadline.saturating_duration_since(now);
            let (next_loading, wait_result) = self
                .loading_condvar
                .wait_timeout(loading, remaining)
                .unwrap_or_else(|p| p.into_inner());
            loading = next_loading;

            if wait_result.timed_out() && *loading {
                return Err(anyhow!(
                    "Timed out while waiting for the speech model to load."
                ));
            }
        }

        Ok(())
    }
}

/// One chunk as appended to the audio sink, for the overlay to follow.
struct ChunkPlayback {
    index: usize,
    duration_secs: f32,
}

/// Runs on a dedicated thread. Receives each chunk from the synthesis loop in
/// playback order and follows its playback, updating the overlay's caption as
/// the audio plays.
///
/// Stores the index of the chunk playing now in `playing`.
///
/// Exits when the request ends or all chunks have played.
fn overlay_updater(
    rx: mpsc::Receiver<ChunkPlayback>,
    chunks: &[String],
    playing: &AtomicUsize,
    lifecycle_state: &AtomicU8,
    generation: &AtomicU64,
    request_id: u64,
    app_handle: &AppHandle,
) {
    loop {
        // Waiting here also covers a chunk whose synthesis lags behind
        // playback: its captions start when its audio does.
        let playback = match rx.recv_timeout(OVERLAY_TICK) {
            Ok(playback) => playback,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if generation.load(Ordering::SeqCst) != request_id {
                    return;
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let Some(chunk) = chunks.get(playback.index) else {
            continue;
        };
        playing.store(playback.index, Ordering::SeqCst);
        if !follow_chunk(
            &playback,
            chunk,
            lifecycle_state,
            generation,
            request_id,
            app_handle,
        ) {
            return;
        }
    }
}

/// Updates the caption through one chunk's playback, on a clock that stops
/// while playback is paused. A chunk longer than one caption is shown as
/// several, each for its share of the audio by character count.
/// Returns false if the request ended first.
fn follow_chunk(
    playback: &ChunkPlayback,
    chunk: &str,
    lifecycle_state: &AtomicU8,
    generation: &AtomicU64,
    request_id: u64,
    app_handle: &AppHandle,
) -> bool {
    let captions = caption_pages(chunk);
    let duration = Duration::from_secs_f32(playback.duration_secs);
    let total_chars = captions.iter().map(|c| c.chars().count()).sum::<usize>() as f32;
    let mut chars_so_far = 0;
    let caption_ends: Vec<Duration> = captions
        .iter()
        .map(|caption| {
            chars_so_far += caption.chars().count();
            duration.mul_f32(chars_so_far as f32 / total_chars)
        })
        .collect();

    // show_speaking_overlay already shows the first chunk's first caption.
    if playback.index > 0 {
        if let Some(caption) = captions.first() {
            show_overlay_caption(app_handle, caption);
        }
    }

    let mut caption_idx = 0;
    let mut elapsed = Duration::ZERO;
    while elapsed < duration {
        if generation.load(Ordering::SeqCst) != request_id {
            return false;
        }
        let state = lifecycle_state.load(Ordering::SeqCst);
        if state == TtsLifecycleState::Paused as u8 {
            thread::sleep(OVERLAY_TICK);
            continue;
        }
        if state != TtsLifecycleState::Speaking as u8 {
            return false;
        }

        while caption_idx + 1 < captions.len() && elapsed >= caption_ends[caption_idx] {
            caption_idx += 1;
            show_overlay_caption(app_handle, &captions[caption_idx]);
        }

        // Advance by the time that actually passed, so oversleeping doesn't
        // accumulate into the overlay lagging behind the audio.
        let started = Instant::now();
        thread::sleep(OVERLAY_TICK.min(duration - elapsed));
        elapsed += started.elapsed();
    }
    true
}

/// Linear crossfade: blend `prev_tail` into the beginning of `samples`.
/// If `samples` is shorter than `prev_tail`, only the overlapping portion is blended
/// and the non-overlapping prefix of `prev_tail` is prepended.
fn apply_crossfade(prev_tail: &[f32], samples: &mut Vec<f32>) {
    let overlap = prev_tail.len().min(samples.len());
    for i in 0..overlap {
        let t = (i + 1) as f32 / (overlap + 1) as f32;
        samples[i] = prev_tail[prev_tail.len() - overlap + i] * (1.0 - t) + samples[i] * t;
    }
    if prev_tail.len() > overlap {
        let prefix = &prev_tail[..prev_tail.len() - overlap];
        samples.splice(0..0, prefix.iter().copied());
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub type TtsEngine = Box<dyn SpeechEngine>;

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

/// Voices of the loaded model, also while a request is synthesizing.
fn loaded_voices<E>(slot: &Mutex<EngineSlot<E>>) -> Vec<Voice> {
    lock_slot(slot).voices.clone()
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

fn set_idle_and_cleanup_for_request(
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
    lifecycle_state: &Arc<AtomicU8>,
    current_sink: &Arc<Mutex<Option<ActiveSink>>>,
    app_handle: &AppHandle,
) -> bool {
    if generation.load(Ordering::SeqCst) != request_id
        || active_request.load(Ordering::SeqCst) != request_id
    {
        clear_active_request_if_owned(active_request, request_id);
        clear_sink_if_owned_by_request(current_sink, request_id);
        return false;
    }

    clear_active_request_if_owned(active_request, request_id);
    lifecycle_state.store(TtsLifecycleState::Idle as u8, Ordering::SeqCst);
    clear_sink_if_owned_by_request(current_sink, request_id);
    end_speech_ui(app_handle);
    true
}

/// Hides the overlay and releases the play/pause shortcut, however speech ends.
fn end_speech_ui(app_handle: &AppHandle) {
    hide_speaking_overlay(app_handle);
    crate::shortcut::unregister_play_pause_shortcut(app_handle);
}

fn clear_active_request_if_owned(active_request: &Arc<AtomicU64>, request_id: u64) {
    let _ = active_request.compare_exchange(request_id, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// Locks the playing sink. Taking or replacing it can't leave it half-updated,
/// so a poisoned lock is recovered.
fn lock_sink(current_sink: &Mutex<Option<ActiveSink>>) -> MutexGuard<'_, Option<ActiveSink>> {
    current_sink.lock().unwrap_or_else(|p| p.into_inner())
}

fn clear_sink_if_owned_by_request(current_sink: &Arc<Mutex<Option<ActiveSink>>>, request_id: u64) {
    let mut sink_guard = lock_sink(current_sink);
    if sink_guard
        .as_ref()
        .is_some_and(|active_sink| active_sink.request_id == request_id)
    {
        if let Some(active_sink) = sink_guard.take() {
            active_sink.sink.stop();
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

/// Longest first chunk. About 1 s of synthesis on an M1 Max with the uint8 model.
const FIRST_CHUNK_MAX_CHARS: usize = 80;

/// Splits text into sentences to synthesize one at a time, as kokoro.js does.
/// A chunk may be at most as long as the text queued before it (or
/// `FIRST_CHUNK_MAX_CHARS`), so playback never waits for synthesis while
/// synthesis runs at least twice as fast as playback.
fn split_for_playback(text: &str, lang: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut queued_chars = 0;
    for sentence in sentencex::segment(lang, text) {
        let mut rest = sentence.trim();
        while !rest.is_empty() {
            let budget = queued_chars.max(FIRST_CHUNK_MAX_CHARS);
            let end = clause_end(rest, budget).unwrap_or(rest.len());
            let chunk = rest[..end].trim();
            queued_chars += chunk.chars().count();
            chunks.push(chunk.to_string());
            rest = rest[end..].trim_start();
        }
    }
    chunks
}

/// When `text` is longer than `budget` characters, returns the byte index just
/// after its last clause boundary within `budget`, trying Kokoro's split points
/// in order (`:;`, then `,—`), as kokoro's `waterfall_last` does. ASCII marks
/// count only before a space, so "3,5" and "10:30" stay whole.
fn clause_end(text: &str, budget: usize) -> Option<usize> {
    let limit = text.char_indices().nth(budget)?.0;
    [":;：；", ",—，、"].into_iter().find_map(|marks| {
        text[..limit].char_indices().rev().find_map(|(i, ch)| {
            let end = i + ch.len_utf8();
            let boundary = marks.contains(ch)
                && (!ch.is_ascii() || text[end..].starts_with(char::is_whitespace));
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
        caption_pages, catch_engine_panic, claim_request, engine_is_loaded, load_selected,
        loaded_voices, request_is_active, split_for_playback, take_engine_for_active_request,
        CurrentRead, EnginePanicked, EngineSlot, LoadingGuard, SpeechText, TakeEngine,
        CAPTION_MAX_CHARS, FIRST_CHUNK_MAX_CHARS,
    };
    use crate::model_families::{Voice, VoiceGender};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;
    use std::time::Duration;

    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace().collect()
    }

    #[test]
    fn speaks_one_sentence_per_chunk() {
        let chunks = split_for_playback("First sentence. Second sentence? Third!", "en");
        assert_eq!(chunks, ["First sentence.", "Second sentence?", "Third!"]);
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
            gender: VoiceGender::Female,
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
        assert_eq!(loaded_voices(&slot), vec![stand_in_voice()]);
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

    fn read_of(text: SpeechText, chunks: Option<&[&str]>, playing: usize) -> CurrentRead {
        CurrentRead {
            request_id: 1,
            text,
            chunks: chunks.map(|chunks| Arc::new(chunks.iter().map(|c| c.to_string()).collect())),
            playing: Arc::new(AtomicUsize::new(playing)),
        }
    }

    fn read_at(chunks: Option<&[&str]>, playing: usize) -> CurrentRead {
        read_of(
            SpeechText::Raw("First. Second. Third.".to_string()),
            chunks,
            playing,
        )
    }

    fn normalized(text: &str) -> SpeechText {
        SpeechText::Normalized(text.to_string())
    }

    #[test]
    fn a_restart_reads_from_the_sentence_playing_now() {
        let chunks: &[&str] = &["First.", "Second.", "Third."];
        assert_eq!(
            read_at(Some(chunks), 0).remaining_text(),
            normalized("First. Second. Third.")
        );
        assert_eq!(
            read_at(Some(chunks), 1).remaining_text(),
            normalized("Second. Third.")
        );
        assert_eq!(
            read_at(Some(chunks), 2).remaining_text(),
            normalized("Third.")
        );
    }

    #[test]
    fn a_restart_before_the_text_is_split_reads_all_of_it() {
        assert_eq!(
            read_at(None, 0).remaining_text(),
            SpeechText::Raw("First. Second. Third.".to_string())
        );
    }

    #[test]
    fn a_restart_before_a_restarted_read_is_split_keeps_it_normalized() {
        let read = read_of(normalized("Second. Third."), None, 0);
        assert_eq!(read.remaining_text(), normalized("Second. Third."));
    }

    #[test]
    fn a_restart_past_the_last_sentence_reads_nothing() {
        assert_eq!(
            read_at(Some(&["First."]), 5).remaining_text(),
            normalized("")
        );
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
