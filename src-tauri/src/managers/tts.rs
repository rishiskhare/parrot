use crate::model_families::{self, LoadContext, SpeechEngine};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait};
use log::{debug, error, info, warn};
use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player};
use serde::Serialize;
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager};
use tts_rs::engines::kokoro::phonemizer::voice_lang;

use crate::managers::history::HistoryManager;
use crate::managers::model::{EngineType, ModelManager};
use crate::settings::{get_settings, ModelUnloadTimeout};
use crate::text_normalization::normalize_text_for_tts;
use crate::utils::{
    hide_speaking_overlay, show_overlay_caption, show_processing_overlay, show_speaking_overlay,
};

/// The built-in default model.
pub const MODEL_ID: &str = "kokoro";
const ENGINE_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(2);
/// Number of samples to crossfade between text-level chunks (10ms @ 24kHz).
/// Matches the crossfade length used by tts-rs for sub-chunk blending.
const CROSSFADE_SAMPLES: usize = 240;

#[derive(Clone, Debug, Serialize)]
pub struct ModelStateEvent {
    pub event_type: String,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub error: Option<String>,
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
    engine: Arc<Mutex<Option<TtsEngine>>>,
    loaded_model_id: Arc<Mutex<Option<String>>>,
    app_handle: AppHandle,
    model_manager: Arc<ModelManager>,
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
    generation: Arc<AtomicU64>,
    active_request: Arc<AtomicU64>,
    lifecycle_state: Arc<AtomicU8>,
    current_sink: Arc<Mutex<Option<ActiveSink>>>,
    last_activity: Arc<AtomicU64>,
    shutdown_signal: Arc<AtomicBool>,
    espeak_ng_path: Option<PathBuf>,
    espeak_ng_data_path: Option<PathBuf>,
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
        let engine = Arc::new(Mutex::new(None));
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

            thread::spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(10));

                    if shutdown_signal_clone.load(Ordering::Relaxed) {
                        break;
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
                            let is_loaded = engine_is_loaded(&engine_clone);
                            if is_loaded {
                                debug!("Unloading TTS model due to inactivity");
                                *engine_clone.lock().unwrap() = None;
                                let _ = app_handle_clone.emit(
                                    "model-state-changed",
                                    ModelStateEvent {
                                        event_type: "unloaded".to_string(),
                                        model_id: None,
                                        model_name: None,
                                        error: None,
                                    },
                                );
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
            loaded_model_id: Arc::new(Mutex::new(None)),
            app_handle: app_handle.clone(),
            model_manager,
            is_loading,
            loading_condvar,
            generation,
            active_request,
            lifecycle_state,
            current_sink,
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

        let request_id = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.active_request.store(request_id, Ordering::SeqCst);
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

    /// Kick off model loading in the background. No-op if already loading or loaded.
    pub fn initiate_model_load(&self) {
        let mut is_loading = self.is_loading.lock().unwrap();
        if *is_loading || engine_is_loaded(&self.engine) {
            return;
        }
        *is_loading = true;

        let engine = Arc::clone(&self.engine);
        let is_loading_arc = Arc::clone(&self.is_loading);
        let condvar = Arc::clone(&self.loading_condvar);
        let app_handle = self.app_handle.clone();
        let model_manager = Arc::clone(&self.model_manager);
        let loaded_model_id = Arc::clone(&self.loaded_model_id);
        let model_id = selected_model_id(&self.app_handle);
        let espeak_ng_path = self.espeak_ng_path.clone();
        let espeak_ng_data_path = self.espeak_ng_data_path.clone();

        thread::spawn(move || {
            // Resolve human-readable name from ModelManager; fall back to ID if missing.
            let model_info = model_manager.get_model_info(&model_id);
            let model_name = model_info
                .as_ref()
                .map(|info| info.name.clone())
                .unwrap_or_else(|| model_id.clone());
            let engine_type = model_info
                .as_ref()
                .map(|info| info.engine_type.clone())
                .unwrap_or(EngineType::Kokoro);

            let model_dir = match model_info
                .as_ref()
                .filter(|_| model_id != MODEL_ID)
                .map(|info| Ok(model_manager.model_dir(info)))
                .unwrap_or_else(|| resolve_kokoro_model_dir(&app_handle))
            {
                Ok(dir) => dir,
                Err(e) => {
                    error!("{}", e);
                    let _ = app_handle.emit("tts-error", e.clone());
                    *is_loading_arc.lock().unwrap() = false;
                    condvar.notify_all();
                    return;
                }
            };

            info!("Loading {} model from {:?}", model_name, model_dir);
            let _ = app_handle.emit(
                "model-state-changed",
                ModelStateEvent {
                    event_type: "loading_started".to_string(),
                    model_id: Some(model_id.clone()),
                    model_name: Some(model_name.clone()),
                    error: None,
                },
            );
            let load_result = model_families::family_for(&engine_type).load(&LoadContext {
                model_dir: &model_dir,
                espeak_bin: espeak_ng_path.clone(),
                espeak_data: espeak_ng_data_path.clone(),
            });

            let load_error = match load_result {
                Err(e) => {
                    let engine_error = format!(
                        "Failed to load {} from {}: {}",
                        model_name,
                        model_dir.display(),
                        e
                    );
                    error!("{}", engine_error);
                    *engine.lock().unwrap() = None;
                    *loaded_model_id.lock().unwrap() = None;
                    Some(engine_error)
                }
                Ok(mut loaded) => {
                    info!("Warming up {} pipeline (espeak-ng + ORT)...", model_name);
                    let warmup_voice = loaded.default_voice();
                    let _ = loaded.synthesize("Hello.", &warmup_voice, 1.0);
                    *engine.lock().unwrap() = Some(loaded);
                    *loaded_model_id.lock().unwrap() = Some(model_id.clone());
                    None
                }
            };

            if let Some(error_msg) = load_error {
                hide_speaking_overlay(&app_handle);
                let _ = app_handle.emit(
                    "model-state-changed",
                    ModelStateEvent {
                        event_type: "loading_failed".to_string(),
                        model_id: Some(model_id.clone()),
                        model_name: Some(model_name),
                        error: Some(error_msg.clone()),
                    },
                );
                let _ = app_handle.emit("tts-error", error_msg);
            } else {
                info!("{} model loaded successfully", model_name);
                let _ = app_handle.emit(
                    "model-state-changed",
                    ModelStateEvent {
                        event_type: "loaded".to_string(),
                        model_id: Some(model_id.clone()),
                        model_name: Some(model_name),
                        error: None,
                    },
                );
            }
            *is_loading_arc.lock().unwrap() = false;
            condvar.notify_all();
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

    pub fn is_model_loaded(&self) -> bool {
        engine_is_loaded(&self.engine)
    }

    pub fn is_model_loading(&self) -> bool {
        *self.is_loading.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Returns all available Kokoro voices in sorted order.
    /// Triggers loading when needed and waits for the load cycle to finish.
    pub fn get_available_voices(&self) -> Result<Vec<String>> {
        if !self.is_model_loaded() {
            self.initiate_model_load();
            self.wait_for_pending_model_load()?;
        }

        if !engine_is_loaded(&self.engine) {
            return Err(anyhow!(
                "Kokoro model is not loaded. Install model files and try again."
            ));
        }

        let voices = collect_available_voices(&self.engine);

        if voices.is_empty() {
            return Err(anyhow!("No Kokoro voices were found in the loaded model."));
        }

        Ok(voices)
    }

    /// Returns the loaded model's id, `None` when nothing is loaded.
    pub fn get_current_model(&self) -> Option<String> {
        if self.is_model_loaded() {
            self.loaded_model_id.lock().unwrap().clone()
        } else {
            None
        }
    }

    /// Unload the Kokoro engine from memory and emit a model-state-changed event.
    pub fn unload_model(&self) -> Result<()> {
        debug!("Unloading TTS model");
        *self.engine.lock().unwrap() = None;
        *self.loaded_model_id.lock().unwrap() = None;
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "unloaded".to_string(),
                model_id: None,
                model_name: None,
                error: None,
            },
        );
        info!("TTS model unloaded");
        Ok(())
    }

    /// Unloads the model immediately if the ModelUnloadTimeout setting is set to Immediately.
    pub fn maybe_unload_immediately(&self, context: &str) {
        let settings = get_settings(&self.app_handle);
        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately
            && self.is_model_loaded()
        {
            info!("Immediately unloading TTS model after {}", context);
            if let Err(e) = self.unload_model() {
                warn!("Failed to immediately unload TTS model: {}", e);
            }
        }
    }

    /// Pause/resume active speech.
    /// Returns `true` when playback is paused, `false` when resumed.
    pub fn toggle_pause(&self) -> Result<bool> {
        let sink_guard = self.current_sink.lock().unwrap();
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

        thread::spawn(move || {
            let started_at = Instant::now();

            {
                let mut loading = is_loading.lock().unwrap();
                while *loading {
                    loading = condvar.wait(loading).unwrap();
                }
            }

            if generation.load(Ordering::SeqCst) != request_id
                || active_request.load(Ordering::SeqCst) != request_id
            {
                return;
            }

            if !engine_is_loaded(&engine) {
                let message = "Kokoro model is not loaded. Install model files and try again.";
                error!("{}", message);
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
                return;
            }

            // Show "Processing..." overlay immediately so the user gets feedback
            // before the first audio chunk is synthesized.
            show_processing_overlay(&app_handle);

            let tts_settings = get_settings(&app_handle);
            let tts_speed = tts_settings.tts_speed;
            let normalized_text = normalize_text_for_tts(&text);

            debug!(
                "Prepared {} input chars into {} chars for TTS",
                text.len(),
                normalized_text.len()
            );

            let resolved_language: Option<String> = if tts_settings.selected_language == "auto" {
                tauri_plugin_os::locale().map(|l| l.replace('_', "-"))
            } else {
                Some(tts_settings.selected_language.clone())
            };
            let selected_voice_override = tts_settings.selected_kokoro_voice.as_deref();
            let available_voices = collect_available_voices(&engine);
            let selected_voice = select_kokoro_voice_for_text(
                resolved_language.as_deref(),
                selected_voice_override,
                &available_voices,
            );

            let chunks = split_for_playback(&normalized_text, sentence_language(&selected_voice));
            if chunks.is_empty() {
                let message = "No readable text found for TTS.";
                error!("{}", message);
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
                return;
            }

            let _stream = match open_output_stream(&app_handle) {
                Ok(s) => s,
                Err(e) => {
                    error!("{}", e);
                    if set_idle_and_cleanup_for_request(
                        &generation,
                        &active_request,
                        request_id,
                        &lifecycle_state,
                        &current_sink,
                        &app_handle,
                    ) {
                        let _ = app_handle.emit("tts-error", e);
                    }
                    return;
                }
            };

            let player = Player::connect_new(_stream.mixer());
            player.pause();
            let shared_sink = Arc::new(player);

            {
                let mut sink_guard = current_sink.lock().unwrap();
                if generation.load(Ordering::SeqCst) != request_id
                    || active_request.load(Ordering::SeqCst) != request_id
                {
                    return;
                }
                *sink_guard = Some(ActiveSink {
                    request_id,
                    sink: shared_sink.clone(),
                });
            }

            if !engine_is_loaded(&engine) {
                let message = "Kokoro model is not loaded. Install model files and try again.";
                error!("{}", message);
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
                return;
            }

            let chunks = Arc::new(chunks);
            let total_chunks = chunks.len();
            let total_chars: usize = chunks.iter().map(|c| c.len()).sum();
            let mut total_synth_secs = 0.0_f32;
            let mut started_playback = false;
            let mut buffered_seconds = 0.0_f32;
            let mut total_audio_seconds = 0.0_f32;
            debug!(
                "TTS split into {} chunks ({} chars) (voice={})",
                total_chunks, total_chars, selected_voice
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
                    shared_sink.stop();
                    clear_active_request_if_owned(&active_request, request_id);
                    clear_sink_if_owned_by_request(&current_sink, request_id);
                    return;
                }

                let synth_start = Instant::now();

                // Take the engine out of its slot so the mutex is released
                // during the (potentially long) synthesize() call. This lets
                // new requests acquire the engine immediately after cancel.
                let mut kokoro_engine = match take_engine_for_active_request(
                    &engine,
                    &generation,
                    &active_request,
                    request_id,
                ) {
                    Some(e) => e,
                    None => {
                        clear_active_request_if_owned(&active_request, request_id);
                        clear_sink_if_owned_by_request(&current_sink, request_id);
                        return;
                    }
                };

                if !request_is_active(&generation, &active_request, request_id) {
                    return_engine_to_slot(&engine, kokoro_engine);
                    clear_active_request_if_owned(&active_request, request_id);
                    clear_sink_if_owned_by_request(&current_sink, request_id);
                    return;
                }

                // Synthesize WITHOUT holding the mutex lock.
                let synth_result = kokoro_engine
                    .synthesize(chunk, &selected_voice, tts_speed)
                    .map_err(|e| format!("TTS synthesis failed: {}", e));

                // Put engine back (brief lock, just a swap).
                return_engine_to_slot(&engine, kokoro_engine);

                let synth_elapsed_secs = synth_start.elapsed().as_secs_f32();

                if !request_is_active(&generation, &active_request, request_id) {
                    shared_sink.stop();
                    clear_active_request_if_owned(&active_request, request_id);
                    clear_sink_if_owned_by_request(&current_sink, request_id);
                    return;
                }

                let synthesis = match synth_result {
                    Ok(synthesis) => synthesis,
                    Err(err) => {
                        error!("{}", err);
                        if set_idle_and_cleanup_for_request(
                            &generation,
                            &active_request,
                            request_id,
                            &lifecycle_state,
                            &current_sink,
                            &app_handle,
                        ) {
                            let _ = app_handle.emit("tts-error", err);
                        }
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
                        shared_sink.stop();
                        clear_active_request_if_owned(&active_request, request_id);
                        clear_sink_if_owned_by_request(&current_sink, request_id);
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
                        thread::spawn(move || {
                            overlay_updater(
                                rx,
                                &overlay_chunks,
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
                let message = "TTS generated empty audio output.";
                error!("{}", message);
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
                return;
            }

            while !shared_sink.empty() {
                if generation.load(Ordering::SeqCst) != request_id
                    || active_request.load(Ordering::SeqCst) != request_id
                {
                    shared_sink.stop();
                    clear_active_request_if_owned(&active_request, request_id);
                    clear_sink_if_owned_by_request(&current_sink, request_id);
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }

            if generation.load(Ordering::SeqCst) == request_id
                && active_request.load(Ordering::SeqCst) == request_id
            {
                clear_active_request_if_owned(&active_request, request_id);
                lifecycle_state.store(TtsLifecycleState::Idle as u8, Ordering::SeqCst);
                clear_sink_if_owned_by_request(&current_sink, request_id);
                hide_speaking_overlay(&app_handle);
                crate::shortcut::unregister_play_pause_shortcut(&app_handle);
                info!(
                    "TTS playback finished in {}ms ({:.2}s audio)",
                    started_at.elapsed().as_millis(),
                    total_audio_seconds
                );

                // Save to history
                if !collected_samples.is_empty() {
                    let history_manager = app_handle.state::<Arc<HistoryManager>>();
                    if let Err(e) = history_manager.save_synthesis(
                        collected_samples,
                        text.clone(),
                        collected_sample_rate,
                    ) {
                        error!("Failed to save TTS history entry: {}", e);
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

        if let Ok(mut sink_guard) = self.current_sink.lock() {
            if let Some(active_sink) = sink_guard.take() {
                active_sink.sink.stop();
            }
        }

        hide_speaking_overlay(&self.app_handle);
    }

    fn wait_for_pending_model_load(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut loading = self.is_loading.lock().unwrap_or_else(|p| p.into_inner());
        while *loading {
            let now = Instant::now();
            if now >= deadline {
                return Err(anyhow!(
                    "Timed out while waiting for Kokoro model loading to finish."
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
                    "Timed out while waiting for Kokoro model loading to finish."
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
/// Exits when the request ends or all chunks have played.
fn overlay_updater(
    rx: mpsc::Receiver<ChunkPlayback>,
    chunks: &[String],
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

fn engine_is_loaded(engine: &Arc<Mutex<Option<TtsEngine>>>) -> bool {
    engine.lock().map(|guard| guard.is_some()).unwrap_or(false)
}

fn collect_available_voices(engine: &Arc<Mutex<Option<TtsEngine>>>) -> Vec<String> {
    let mut voices = Vec::new();

    let guard = engine.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(engine) = guard.as_ref() {
        voices.extend(engine.list_voices());
    }
    drop(guard);

    voices.sort_unstable();
    voices.dedup();
    voices.retain(|voice| !voice.trim().is_empty());
    voices
}

fn request_is_active(
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
) -> bool {
    generation.load(Ordering::SeqCst) == request_id
        && active_request.load(Ordering::SeqCst) == request_id
}

/// Take the engine out of its slot so synthesis can proceed without holding the mutex.
/// Returns `None` if the request was cancelled while waiting.
/// The caller is responsible for putting the engine back after synthesis.
fn take_engine_for_active_request(
    engine_slot: &Arc<Mutex<Option<TtsEngine>>>,
    generation: &Arc<AtomicU64>,
    active_request: &Arc<AtomicU64>,
    request_id: u64,
) -> Option<TtsEngine> {
    loop {
        if !request_is_active(generation, active_request, request_id) {
            return None;
        }

        match engine_slot.try_lock() {
            Ok(mut guard) => {
                if let Some(engine) = guard.take() {
                    return Some(engine);
                }
                // Engine was taken by another worker; wait for it to be put back.
                drop(guard);
                thread::sleep(ENGINE_LOCK_POLL_INTERVAL);
            }
            Err(TryLockError::WouldBlock) => thread::sleep(ENGINE_LOCK_POLL_INTERVAL),
            Err(TryLockError::Poisoned(poisoned)) => return poisoned.into_inner().take(),
        }
    }
}

/// Put the engine back into its slot after synthesis.
fn return_engine_to_slot(engine_slot: &Arc<Mutex<Option<TtsEngine>>>, engine: TtsEngine) {
    match engine_slot.lock() {
        Ok(mut guard) => *guard = Some(engine),
        Err(poisoned) => *poisoned.into_inner() = Some(engine),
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
    hide_speaking_overlay(app_handle);
    true
}

fn clear_active_request_if_owned(active_request: &Arc<AtomicU64>, request_id: u64) {
    let _ = active_request.compare_exchange(request_id, 0, Ordering::SeqCst, Ordering::SeqCst);
}

fn select_kokoro_voice_for_text(
    language_hint: Option<&str>,
    selected_voice_override: Option<&str>,
    available_voices: &[String],
) -> String {
    if let Some(preferred_voice) =
        resolve_preferred_voice_selection(selected_voice_override, available_voices)
    {
        return preferred_voice;
    }

    let preferred_language = normalize_kokoro_language_code(language_hint).unwrap_or("en-us");

    select_voice_for_language(preferred_language, available_voices)
}

fn resolve_preferred_voice_selection(
    preferred_voice: Option<&str>,
    available_voices: &[String],
) -> Option<String> {
    let preferred = preferred_voice?.trim();
    if preferred.is_empty() {
        return None;
    }

    available_voices
        .iter()
        .find(|voice| voice.eq_ignore_ascii_case(preferred))
        .cloned()
}

fn select_voice_for_language(language: &str, available_voices: &[String]) -> String {
    let mut canonical_voices: Vec<&str> = available_voices
        .iter()
        .filter_map(|voice| {
            let trimmed = voice.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
        .collect();
    canonical_voices.sort_unstable();
    canonical_voices.dedup();

    let prefixes = voice_prefixes_for_language(language);
    let fallback_prefixes = voice_prefixes_for_language("en-us");

    for prefix in prefixes {
        if let Some(voice) = canonical_voices
            .iter()
            .find(|voice| voice.starts_with(prefix))
            .copied()
        {
            return voice.to_string();
        }
    }

    for prefix in fallback_prefixes {
        if let Some(voice) = canonical_voices
            .iter()
            .find(|voice| voice.starts_with(prefix))
            .copied()
        {
            return voice.to_string();
        }
    }

    canonical_voices
        .first()
        .map(|voice| voice.to_string())
        .unwrap_or_else(|| "af_heart".to_string())
}

fn voice_prefixes_for_language(language: &str) -> &'static [&'static str] {
    match language {
        "en-gb" => &["bf_", "bm_"],
        "es" => &["ef_", "em_"],
        "fr" => &["ff_"],
        "hi" => &["hf_", "hm_"],
        "it" => &["if_", "im_"],
        "ja" => &["jf_", "jm_"],
        "pt-br" => &["pf_", "pm_"],
        "cmn" => &["zf_", "zm_"],
        _ => &["af_", "am_"],
    }
}

fn normalize_kokoro_language_code(language: Option<&str>) -> Option<&'static str> {
    let raw = language?.trim();
    if raw.is_empty() {
        return None;
    }

    let normalized = raw.to_ascii_lowercase().replace('_', "-");
    let base = normalized.split('-').next().unwrap_or_default();

    if matches!(normalized.as_str(), "en-gb" | "en-uk") {
        return Some("en-gb");
    }
    if matches!(
        normalized.as_str(),
        "zh-hans"
            | "zh-hant"
            | "zh-cn"
            | "zh-tw"
            | "zh-hk"
            | "cmn"
            | "cmn-hans"
            | "cmn-hant"
            | "yue"
            | "yue-hk"
    ) {
        return Some("cmn");
    }
    if normalized == "pt-br" {
        return Some("pt-br");
    }

    match base {
        "en" => Some("en-us"),
        "es" => Some("es"),
        "fr" => Some("fr"),
        "hi" => Some("hi"),
        "it" => Some("it"),
        "ja" | "jp" => Some("ja"),
        "pt" => Some("pt-br"),
        "zh" => Some("cmn"),
        _ => None,
    }
}

fn clear_sink_if_owned_by_request(current_sink: &Arc<Mutex<Option<ActiveSink>>>, request_id: u64) {
    if let Ok(mut sink_guard) = current_sink.lock() {
        let is_owned = sink_guard
            .as_ref()
            .map(|active_sink| active_sink.request_id == request_id)
            .unwrap_or(false);
        if !is_owned {
            return;
        }

        if let Some(active_sink) = sink_guard.take() {
            active_sink.sink.stop();
        }
    }
}

/// The selected model id, falling back to the built-in Kokoro model.
pub fn selected_model_id(app_handle: &AppHandle) -> String {
    let selected = get_settings(app_handle).selected_model;
    if selected.is_empty() {
        MODEL_ID.to_string()
    } else {
        selected
    }
}

fn resolve_kokoro_model_dir(app_handle: &AppHandle) -> std::result::Result<PathBuf, String> {
    let app_data_candidate = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {}", e))?
        .join("models")
        .join("kokoro");
    if app_data_candidate.is_dir() {
        return Ok(app_data_candidate);
    }

    let resource_candidate = app_handle
        .path()
        .resolve("models/kokoro", BaseDirectory::Resource)
        .map_err(|e| format!("Failed to resolve app resource directory: {}", e))?;
    if resource_candidate.is_dir() {
        return Ok(resource_candidate);
    }

    Err(
        "Kokoro model directory not found. Expected <AppData>/models/kokoro or bundled resources/models/kokoro."
            .to_string(),
    )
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

/// sentencex language code for a voice, e.g. "af_heart" -> "en", "zf_xiaobei" -> "zh".
fn sentence_language(voice: &str) -> &'static str {
    match voice_lang(voice) {
        "en-us" | "en-gb" => "en",
        "pt-br" => "pt",
        "cmn" => "zh",
        lang => lang,
    }
}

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
const CAPTION_MAX_CHARS: usize = 100;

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
        caption_pages, normalize_kokoro_language_code, request_is_active,
        select_kokoro_voice_for_text, select_voice_for_language, sentence_language,
        split_for_playback, take_engine_for_active_request, CAPTION_MAX_CHARS,
        FIRST_CHUNK_MAX_CHARS,
    };
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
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

    #[test]
    fn maps_voices_to_sentence_languages() {
        assert_eq!(sentence_language("af_heart"), "en");
        assert_eq!(sentence_language("bf_emma"), "en");
        assert_eq!(sentence_language("pf_dora"), "pt");
        assert_eq!(sentence_language("zf_xiaobei"), "zh");
        assert_eq!(sentence_language("jf_alpha"), "ja");
        assert_eq!(sentence_language("hf_alpha"), "hi");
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
    fn selects_french_voice_when_available() {
        let voices = vec![
            "af_heart".to_string(),
            "ff_siwis".to_string(),
            "bf_emma".to_string(),
        ];
        let selected = select_kokoro_voice_for_text(Some("fr"), None, &voices);
        assert_eq!(selected, "ff_siwis");
    }

    #[test]
    fn normalizes_all_kokoro_supported_languages() {
        assert_eq!(normalize_kokoro_language_code(Some("en-US")), Some("en-us"));
        assert_eq!(normalize_kokoro_language_code(Some("en-GB")), Some("en-gb"));
        assert_eq!(normalize_kokoro_language_code(Some("es-AR")), Some("es"));
        assert_eq!(normalize_kokoro_language_code(Some("fr-CA")), Some("fr"));
        assert_eq!(normalize_kokoro_language_code(Some("hi-IN")), Some("hi"));
        assert_eq!(normalize_kokoro_language_code(Some("it-IT")), Some("it"));
        assert_eq!(normalize_kokoro_language_code(Some("ja-JP")), Some("ja"));
        assert_eq!(normalize_kokoro_language_code(Some("pt-PT")), Some("pt-br"));
        assert_eq!(normalize_kokoro_language_code(Some("zh-Hant")), Some("cmn"));
        assert_eq!(normalize_kokoro_language_code(Some("zh-CN")), Some("cmn"));
        assert_eq!(normalize_kokoro_language_code(Some("yue")), Some("cmn"));
        assert_eq!(normalize_kokoro_language_code(Some("cmn")), Some("cmn"));
    }

    #[test]
    fn selects_voice_for_each_supported_kokoro_language() {
        let voices = vec![
            "af_heart".to_string(),
            "bf_emma".to_string(),
            "ef_dora".to_string(),
            "ff_siwis".to_string(),
            "hf_beta".to_string(),
            "if_alpha".to_string(),
            "jf_alpha".to_string(),
            "pf_dora".to_string(),
            "zf_xiaobei".to_string(),
        ];

        assert!(select_voice_for_language("en-us", &voices).starts_with("af_"));
        assert!(select_voice_for_language("en-gb", &voices).starts_with("bf_"));
        assert!(select_voice_for_language("es", &voices).starts_with("ef_"));
        assert!(select_voice_for_language("fr", &voices).starts_with("ff_"));
        assert!(select_voice_for_language("hi", &voices).starts_with("hf_"));
        assert!(select_voice_for_language("it", &voices).starts_with("if_"));
        assert!(select_voice_for_language("ja", &voices).starts_with("jf_"));
        assert!(select_voice_for_language("pt-br", &voices).starts_with("pf_"));
        assert!(select_voice_for_language("cmn", &voices).starts_with("zf_"));
    }

    #[test]
    fn selected_voice_override_has_priority() {
        let voices = vec![
            "af_heart".to_string(),
            "ff_siwis".to_string(),
            "jf_alpha".to_string(),
        ];

        let selected = select_kokoro_voice_for_text(Some("fr"), Some("jf_alpha"), &voices);
        assert_eq!(selected, "jf_alpha");
    }

    #[test]
    fn selected_voice_override_falls_back_when_unavailable() {
        let voices = vec!["af_heart".to_string(), "ff_siwis".to_string()];
        let selected = select_kokoro_voice_for_text(Some("fr"), Some("jf_alpha"), &voices);
        assert_eq!(selected, "ff_siwis");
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
    fn engine_take_aborts_when_request_is_cancelled() {
        let engine_slot = Arc::new(Mutex::new(None::<super::TtsEngine>));
        let generation = Arc::new(AtomicU64::new(5));
        let active_request = Arc::new(AtomicU64::new(5));

        // Slot is None, so take_engine will keep polling.
        // Cancel the request so it gives up.
        let engine_slot_for_worker = Arc::clone(&engine_slot);
        let generation_for_worker = Arc::clone(&generation);
        let active_request_for_worker = Arc::clone(&active_request);
        let worker = thread::spawn(move || {
            take_engine_for_active_request(
                &engine_slot_for_worker,
                &generation_for_worker,
                &active_request_for_worker,
                5,
            )
            .is_none()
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
        assert_eq!(captions.len(), 3);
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
