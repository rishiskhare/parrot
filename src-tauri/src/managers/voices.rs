//! The voices the user cloned, and the recording that a new one comes from.
//! Each voice has a folder with its data and its recording, which can make the
//! voice again if a future model needs other data.

use anyhow::{Context, Result};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

use crate::audio::save_wav_file;
use crate::microphone;
use crate::model_families::pokka::cloning::{
    encode_voice, extract_speech, MAX_SPEECH_SECONDS, MIN_SPEECH_SECONDS, SPEECH_SAMPLE_RATE,
};
use crate::model_families::{ClonedVoice, Voice};

const VOICE_FILE: &str = "voice.json";
const RECORDING_FILE: &str = "recording.wav";
/// Holds a voice until all of it is saved.
const UNFINISHED_FOLDER: &str = ".unfinished";

/// A recording ends after this time, however little speech it has.
const MAX_RECORDING: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// What is saved in [`VOICE_FILE`]. The folder's name is the voice's ID.
#[derive(Serialize, Deserialize)]
struct VoiceFile {
    name: String,
    language: String,
    latents: Vec<f32>,
}

/// Sent as `voice-recording-progress` during a recording.
#[derive(Clone, Serialize)]
struct RecordingProgress {
    speech_seconds: f32,
    /// False once the recording has ended and becomes a voice.
    is_recording: bool,
}

/// A recorded voice that isn't saved yet.
struct Draft {
    speech: Vec<f32>,
    latents: Vec<f32>,
}

/// The latest recording.
#[derive(Default)]
struct Recorder {
    /// Counts the recordings, so an older one can't replace a newer one.
    id: u64,
    /// Clearing it ends the recording.
    is_recording: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), String>>>,
    draft: Option<Draft>,
}

pub struct VoiceManager {
    app_handle: AppHandle,
    folder: PathBuf,
    voices: Mutex<Vec<Arc<ClonedVoice>>>,
    recorder: Mutex<Recorder>,
}

impl VoiceManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        let folder = app_handle.path().app_data_dir()?.join("voices");
        Ok(Self {
            app_handle: app_handle.clone(),
            voices: Mutex::new(load_voices(&folder)),
            folder,
            recorder: Mutex::default(),
        })
    }

    /// The voices that speak one of `languages`, oldest first.
    pub fn list(&self, languages: &[String]) -> Vec<Voice> {
        self.lock_voices()
            .iter()
            .filter(|voice| languages.contains(&voice.language))
            .map(|voice| voice.describe())
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<Arc<ClonedVoice>> {
        self.lock_voices()
            .iter()
            .find(|voice| voice.id == id)
            .cloned()
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut voices = self.lock_voices();
        let index = voices
            .iter()
            .position(|voice| voice.id == id)
            .with_context(|| format!("Voice not found: {id}"))?;
        fs::remove_dir_all(self.folder.join(id))?;
        voices.remove(index);
        info!("Deleted cloned voice {id}");
        Ok(())
    }

    /// Starts to record a voice for the model in `model_dir`, instead of any
    /// earlier recording. It ends by itself after enough speech.
    pub fn start_recording(self: &Arc<Self>, model_dir: PathBuf) {
        let mut recorder = self.lock_recorder();
        discard(&mut recorder);
        let id = recorder.id;
        recorder.is_recording.store(true, Ordering::SeqCst);
        let is_recording = Arc::clone(&recorder.is_recording);
        let manager = Arc::clone(self);
        recorder.thread = Some(thread::spawn(move || {
            let draft = manager.record(id, &is_recording, &model_dir)?;
            let mut recorder = manager.lock_recorder();
            if recorder.id == id {
                recorder.draft = Some(draft);
            }
            Ok(())
        }));
    }

    /// Ends the recording early and keeps it.
    pub fn stop_recording(&self) {
        let recorder = self.lock_recorder();
        recorder.is_recording.store(false, Ordering::SeqCst);
    }

    /// Ends the recording and forgets it.
    pub fn discard_recording(&self) {
        discard(&mut self.lock_recorder());
    }

    /// Like `discard_recording`, but keeps a recording that has already ended.
    pub fn discard_unfinished_recording(&self) {
        let mut recorder = self.lock_recorder();
        if recorder.is_recording.load(Ordering::SeqCst) {
            discard(&mut recorder);
        }
    }

    /// Whether the microphone is in use.
    pub fn is_recording(&self) -> bool {
        self.lock_recorder().is_recording.load(Ordering::SeqCst)
    }

    /// Waits until the recording has become a voice, or returns why it can't.
    pub fn wait_for_recording(&self) -> Result<(), String> {
        let thread = self.lock_recorder().thread.take();
        match thread.map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err("The recording failed. Try again.".to_string()),
            None => Err("Nothing is being recorded.".to_string()),
        }
    }

    /// The recorded voice before it is saved.
    pub fn recorded_voice(&self, language: String) -> Option<ClonedVoice> {
        let recorder = self.lock_recorder();
        recorder.draft.as_ref().map(|draft| ClonedVoice {
            id: String::new(),
            name: String::new(),
            language,
            latents: draft.latents.clone(),
        })
    }

    /// Saves the recorded voice.
    pub fn save_recorded(&self, name: &str, language: String) -> Result<Voice> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "The voice needs a name.");
        let mut recorder = self.lock_recorder();
        let draft = recorder.draft.as_ref().context("No voice is recorded.")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let voice = ClonedVoice {
            id: format!("cloned-{}", now.as_millis()),
            name: name.to_string(),
            language,
            latents: draft.latents.clone(),
        };
        save_voice(&self.folder, &voice, &draft.speech)?;
        info!("Saved cloned voice {}", voice.id);
        recorder.draft = None;

        let described = voice.describe();
        self.lock_voices().push(Arc::new(voice));
        Ok(described)
    }

    fn record(
        &self,
        id: u64,
        is_recording: &AtomicBool,
        model_dir: &Path,
    ) -> Result<Draft, String> {
        let speech = self.record_speech(id, is_recording);
        is_recording.store(false, Ordering::SeqCst);
        let speech = speech?;
        if self.lock_recorder().id != id {
            return Err("The recording was stopped.".to_string());
        }

        let speech_seconds = speech.len() as f32 / SPEECH_SAMPLE_RATE as f32;
        check_length(speech_seconds)?;
        self.report(id, speech_seconds, false);
        let latents = encode_voice(model_dir, &speech).map_err(|e| {
            error!("Couldn't clone the voice: {e}");
            "Parrot couldn't create the voice. Try again.".to_string()
        })?;
        Ok(Draft { speech, latents })
    }

    /// Tells the UI about a recording, unless it was discarded.
    fn report(&self, id: u64, speech_seconds: f32, is_recording: bool) {
        if self.lock_recorder().id != id {
            return;
        }
        let progress = RecordingProgress {
            speech_seconds,
            is_recording,
        };
        let _ = self.app_handle.emit("voice-recording-progress", progress);
    }

    /// Uses the microphone until there is enough speech, and returns the speech.
    fn record_speech(&self, id: u64, is_recording: &AtomicBool) -> Result<Vec<f32>, String> {
        let microphone = microphone::record()?;
        let started = Instant::now();
        let mut recording: Vec<f32> = Vec::new();
        let mut speech = Vec::new();
        let mut speech_seconds = 0.0;
        while is_recording.load(Ordering::SeqCst)
            && speech_seconds < MAX_SPEECH_SECONDS
            && started.elapsed() < MAX_RECORDING
        {
            thread::sleep(PROGRESS_INTERVAL);
            recording.extend(microphone.samples.try_iter().flatten());
            speech = extract_speech(&recording, microphone.sample_rate)?;
            speech_seconds = speech.len() as f32 / SPEECH_SAMPLE_RATE as f32;
            self.report(id, speech_seconds, true);
        }
        info!(
            "Recorded {speech_seconds:.1}s of speech in {:.1}s",
            started.elapsed().as_secs_f32()
        );
        Ok(speech)
    }

    fn lock_voices(&self) -> MutexGuard<'_, Vec<Arc<ClonedVoice>>> {
        self.voices.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_recorder(&self) -> MutexGuard<'_, Recorder> {
        self.recorder.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Ends a recording in progress and forgets it.
fn discard(recorder: &mut Recorder) {
    recorder.is_recording.store(false, Ordering::SeqCst);
    *recorder = Recorder {
        id: recorder.id + 1,
        ..Recorder::default()
    };
}

/// Returns what to tell the user if a recording has too little speech.
fn check_length(speech_seconds: f32) -> Result<(), String> {
    if speech_seconds == 0.0 {
        return Err(format!(
            "Parrot heard no clear speech. Record in a quiet place. {}",
            microphone::HELP
        ));
    }
    if speech_seconds < MIN_SPEECH_SECONDS {
        return Err(format!(
            "Parrot heard only {speech_seconds:.1} seconds of speech. Record at least {MIN_SPEECH_SECONDS}."
        ));
    }
    Ok(())
}

fn save_voice(folder: &Path, voice: &ClonedVoice, speech: &[f32]) -> Result<()> {
    let unfinished = folder.join(UNFINISHED_FOLDER);
    if unfinished.exists() {
        fs::remove_dir_all(&unfinished)?;
    }
    fs::create_dir_all(&unfinished)?;
    save_wav_file(unfinished.join(RECORDING_FILE), speech, SPEECH_SAMPLE_RATE)?;
    let file = VoiceFile {
        name: voice.name.clone(),
        language: voice.language.clone(),
        latents: voice.latents.clone(),
    };
    fs::write(unfinished.join(VOICE_FILE), serde_json::to_vec(&file)?)?;
    fs::rename(&unfinished, folder.join(&voice.id))?;
    Ok(())
}

/// Loads the saved voices, oldest first. Skips one that can't be read.
fn load_voices(folder: &Path) -> Vec<Arc<ClonedVoice>> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new(); // No voice was saved yet.
    };
    let mut voices: Vec<_> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|id| !id.starts_with('.'))
        .filter_map(|id| match load_voice(folder, &id) {
            Ok(voice) => Some(Arc::new(voice)),
            Err(e) => {
                warn!("Skipping cloned voice {id}: {e:#}");
                None
            }
        })
        .collect();
    voices.sort_by(|a, b| a.id.cmp(&b.id));
    voices
}

fn load_voice(folder: &Path, id: &str) -> Result<ClonedVoice> {
    let file: VoiceFile = serde_json::from_slice(&fs::read(folder.join(id).join(VOICE_FILE))?)?;
    Ok(ClonedVoice {
        id: id.to_string(),
        name: file.name,
        language: file.language,
        latents: file.latents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_voices_load_again() {
        let folder = std::env::temp_dir().join(format!("parrot-voices-{}", std::process::id()));
        let voice = |id: &str| ClonedVoice {
            id: id.to_string(),
            name: "Ana \"Nana\" 🦜".to_string(),
            language: "pt".to_string(),
            latents: vec![0.1, -1.0 / 3.0, f32::MIN_POSITIVE, 1e7],
        };
        assert!(load_voices(&folder).is_empty());
        save_voice(&folder, &voice("cloned-2"), &[0.5; 240]).unwrap();
        // What a save that was interrupted leaves behind.
        fs::create_dir_all(folder.join(UNFINISHED_FOLDER).join("old")).unwrap();
        save_voice(&folder, &voice("cloned-1"), &[0.5; 240]).unwrap();
        fs::create_dir_all(folder.join("cloned-3")).unwrap();

        let loaded = load_voices(&folder);
        let recording = hound::WavReader::open(folder.join("cloned-1").join(RECORDING_FILE))
            .map(|wav| (wav.spec().sample_rate, wav.len()));
        let files = fs::read_dir(folder.join("cloned-1")).unwrap().count();
        fs::remove_dir_all(&folder).unwrap();

        assert_eq!(
            loaded,
            [voice("cloned-1"), voice("cloned-2")]
                .map(Arc::new)
                .to_vec()
        );
        assert_eq!(recording.unwrap(), (SPEECH_SAMPLE_RATE, 240));
        assert_eq!(files, 2);
    }

    #[test]
    fn explains_why_a_recording_is_too_short() {
        assert!(check_length(0.0).unwrap_err().contains("no clear speech"));
        assert!(check_length(3.21).unwrap_err().contains("only 3.2 seconds"));
        assert!(check_length(4.99).is_err());
        assert!(check_length(5.0).is_ok());
    }

    #[test]
    fn a_discarded_recording_stops_and_is_outdated() {
        let mut recorder = Recorder::default();
        let is_recording = Arc::clone(&recorder.is_recording);
        is_recording.store(true, Ordering::SeqCst);
        recorder.draft = Some(Draft {
            speech: Vec::new(),
            latents: Vec::new(),
        });
        discard(&mut recorder);
        assert!(!is_recording.load(Ordering::SeqCst));
        assert!(recorder.draft.is_none());
        assert_eq!(recorder.id, 1);
        // The next recording must not start the old one again.
        recorder.is_recording.store(true, Ordering::SeqCst);
        assert!(!is_recording.load(Ordering::SeqCst));
    }
}
