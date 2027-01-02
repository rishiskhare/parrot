//! Recording from the system's default microphone.

use std::error::Error;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use log::error;
use rodio::microphone::{Microphone, MicrophoneBuilder};
use rodio::Source;

/// What to tell the user when the microphone doesn't work or sends nothing. A
/// system that blocks it can look like either of these.
pub const HELP: &str = if cfg!(target_os = "macos") {
    "Check that a microphone is connected, and that Parrot is on in System Settings > Privacy & Security > Microphone."
} else if cfg!(windows) {
    "Check that a microphone is connected, and that \"Let desktop apps access your microphone\" is on in Settings > Privacy & security > Microphone."
} else {
    "Check that the right microphone is connected and on."
};

/// How often new audio is collected. The microphone's buffer holds 100 ms.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// A recording in progress. Dropping it turns the microphone off.
pub struct Recording {
    /// Mono samples, as they arrive.
    pub samples: Receiver<Vec<f32>>,
    pub sample_rate: u32,
}

/// Starts to record. The audio is collected on its own thread, so slow work on
/// the samples can't lose any.
pub fn record() -> Result<Recording, String> {
    let (samples_sender, samples) = mpsc::channel();
    let (opened_sender, opened) = mpsc::channel();

    thread::spawn(move || {
        let mut microphone = match open() {
            Ok(microphone) => microphone,
            Err(e) => {
                let _ = opened_sender.send(Err(e));
                return;
            }
        };
        let channels = usize::from(microphone.channels().get());
        let _ = opened_sender.send(Ok(microphone.sample_rate().get()));

        loop {
            thread::sleep(POLL_INTERVAL);
            // Only what has arrived, because asking for more waits for it, and
            // a microphone that is unplugged or blocked never sends any.
            let arrived = microphone.size_hint().0;
            let interleaved: Vec<f32> = microphone
                .by_ref()
                .take(arrived - arrived % channels)
                .collect();
            let mono: Vec<f32> = interleaved
                .chunks_exact(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32)
                .collect();
            if samples_sender.send(mono).is_err() {
                return; // The recording was dropped.
            }
        }
    });

    let sample_rate = opened.recv().unwrap_or_else(|e| Err(e.into()));
    Ok(Recording {
        samples,
        sample_rate: sample_rate.map_err(|e| {
            error!("Couldn't open the microphone: {e} ({:?})", e.source());
            format!("Parrot can't use the microphone. {HELP}")
        })?,
    })
}

fn open() -> Result<Microphone, Box<dyn Error + Send + Sync>> {
    Ok(MicrophoneBuilder::new()
        .default_device()?
        .default_config()?
        .open_stream()?)
}
