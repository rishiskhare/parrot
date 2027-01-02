//! The playback of one read. It keeps the audio of every chunk, so skipping
//! back to a sentence plays it again at once.

use rodio::buffer::SamplesBuffer;
use rodio::mixer::Mixer;
use rodio::queue::SourcesQueueOutput;
use rodio::Player;
use serde::Deserialize;
use specta::Type;
use std::num::NonZero;
use std::sync::{Mutex, MutexGuard};

/// Number of samples to crossfade between chunks (10ms @ 24kHz).
/// Matches the crossfade length the Kokoro model uses between its sub-chunks
/// (`model_families/kokoro/model.rs`).
const CROSSFADE_SAMPLES: usize = 240;

/// A piece of text synthesized in one call: a sentence, or a part of a long one.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub text: String,
    pub starts_sentence: bool,
}

/// Which sentence to skip to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SentenceSkip {
    Previous,
    Next,
}

/// Where playback is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Index of the chunk playing now.
    pub chunk: usize,
    /// How much of the chunk has played, from 0 to 1.
    pub progress: f32,
    /// Whether a sentence follows the one playing now.
    pub has_next_sentence: bool,
}

/// What a read has synthesized.
pub struct Synthesized {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    /// The text that `samples` speak, if that isn't the whole read: a skip can
    /// pass sentences before they are synthesized.
    pub partial_text: Option<String>,
}

pub struct Playback {
    chunks: Vec<Chunk>,
    state: Mutex<State>,
}

struct State {
    mixer: Mixer,
    /// Plays `queued`. A skip replaces it, because rodio's own `clear` waits
    /// for the audio device and can drop a sound that is added later.
    player: Player,
    /// The player's output, until it has a sound. The mixer would play the
    /// start of the first sound at a wrong speed if it got the output earlier.
    output: Option<SourcesQueueOutput>,
    paused: bool,
    stopped: bool,
    sample_rate: NonZero<u32>,
    /// Each chunk's audio, once it is synthesized. Empty if it makes no sound.
    audio: Vec<Option<Vec<f32>>>,
    /// Index of the first chunk that isn't queued yet.
    next: usize,
    /// The sounds given to `player`, in order.
    queued: Vec<Sound>,
    /// The end of the last queued chunk, held back to blend into the next one.
    tail: Option<Tail>,
}

/// A part of a chunk's audio, as given to the player.
struct Sound {
    chunk: usize,
    /// Where in the chunk it starts, and how long the whole chunk is.
    start_secs: f32,
    chunk_secs: f32,
}

struct Tail {
    samples: Vec<f32>,
    sound: Sound,
}

impl Playback {
    /// Plays `chunks` from index `start` as their audio is inserted. `chunks`
    /// must not be empty.
    pub fn new(mixer: &Mixer, chunks: Vec<Chunk>, start: usize) -> Self {
        let (player, output) = Player::new();
        let state = State {
            mixer: mixer.clone(),
            player,
            output: Some(output),
            paused: false,
            stopped: false,
            sample_rate: NonZero::<u32>::MIN,
            audio: vec![None; chunks.len()],
            next: start,
            queued: Vec::new(),
            tail: None,
        };
        Self {
            chunks,
            state: Mutex::new(state),
        }
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// The chunk to synthesize next: the first one from the position playing
    /// now that has no audio. `None` if playback has all it needs.
    pub fn missing_chunk(&self) -> Option<usize> {
        let next = self.lock().next;
        (next < self.chunks.len()).then_some(next)
    }

    /// Adds a chunk's audio, and plays it when its turn comes.
    pub fn insert(&self, chunk: usize, samples: Vec<f32>, sample_rate: NonZero<u32>) {
        let mut state = self.lock();
        if state.stopped {
            return;
        }
        state.sample_rate = sample_rate;
        state.audio[chunk] = Some(samples);
        state.queue_ready_chunks();
    }

    /// Whether everything up to the end of the text has played.
    pub fn is_finished(&self) -> bool {
        let state = self.lock();
        state.next == self.chunks.len() && state.player.empty()
    }

    pub fn set_paused(&self, paused: bool) {
        let mut state = self.lock();
        state.paused = paused;
        state.apply_pause();
    }

    /// Silences playback for good.
    pub fn stop(&self) {
        let mut state = self.lock();
        state.stopped = true;
        state.player.stop();
    }

    /// Continues from the start of the previous or next sentence. Before the
    /// first sentence, that is the first sentence again. Does nothing after the
    /// last one. A paused playback stays paused.
    pub fn skip(&self, skip: SentenceSkip) {
        let mut state = self.lock();
        let playing = self.position_of(&state).chunk;
        let target = match skip {
            SentenceSkip::Previous => Some(self.previous_sentence(&state, playing)),
            SentenceSkip::Next => self.next_sentence(&state, playing),
        };
        let Some(target) = target.filter(|_| !state.stopped) else {
            return;
        };
        state.player.stop();
        let (player, output) = Player::new();
        state.player = player;
        state.output = Some(output);
        state.apply_pause();
        state.next = target;
        state.queued.clear();
        state.tail = None;
        state.queue_ready_chunks();
    }

    pub fn position(&self) -> Position {
        self.position_of(&self.lock())
    }

    /// The audio of every synthesized chunk, in the order of the text.
    pub fn synthesized(&self) -> Synthesized {
        let state = self.lock();
        let spoken: Vec<(&Chunk, &Vec<f32>)> = self
            .chunks
            .iter()
            .zip(&state.audio)
            .filter_map(|(chunk, audio)| Some((chunk, audio.as_ref()?)))
            .collect();
        let partial_text =
            (spoken.len() < self.chunks.len()).then(|| join_text(spoken.iter().map(|s| s.0)));
        Synthesized {
            samples: spoken.iter().flat_map(|s| s.1).copied().collect(),
            sample_rate: state.sample_rate.get(),
            partial_text,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn position_of(&self, state: &State) -> Position {
        // The player drops each sound as it ends, so the rest are still to play.
        let ended = state.queued.len().saturating_sub(state.player.len());
        let (chunk, progress) = if let Some(sound) = state.queued.get(ended) {
            let played = sound.start_secs + state.player.get_pos().as_secs_f32();
            (sound.chunk, (played / sound.chunk_secs).min(1.0))
        } else if let Some(last) = state.queued.last() {
            // Everything queued has played, and the next chunk isn't ready.
            (last.chunk, 1.0)
        } else {
            (state.next.min(self.chunks.len() - 1), 0.0)
        };
        Position {
            chunk,
            progress,
            has_next_sentence: self.next_sentence(state, chunk).is_some(),
        }
    }

    /// Start of the sentence before the one `playing` belongs to, or of that
    /// sentence if it is the first.
    fn previous_sentence(&self, state: &State, playing: usize) -> usize {
        let current = (0..=playing)
            .rev()
            .find(|&i| self.chunks[i].starts_sentence)
            .unwrap_or(0);
        (0..current)
            .rev()
            .find(|&i| self.is_audible_sentence(state, i))
            .unwrap_or(current)
    }

    fn next_sentence(&self, state: &State, playing: usize) -> Option<usize> {
        (playing + 1..self.chunks.len()).find(|&i| self.is_audible_sentence(state, i))
    }

    /// Whether a sentence starts at `start` that makes a sound, as far as is
    /// known. A skip to a silent one, such as "* * *", would go back to where
    /// it started.
    fn is_audible_sentence(&self, state: &State, start: usize) -> bool {
        let is_silent = |i: usize| state.audio[i].as_ref().is_some_and(Vec::is_empty);
        self.chunks[start].starts_sentence
            && (start..self.chunks.len())
                .take_while(|&i| i == start || !self.chunks[i].starts_sentence)
                .any(|i| !is_silent(i))
    }
}

impl State {
    fn apply_pause(&self) {
        if self.paused {
            self.player.pause();
        } else {
            self.player.play();
        }
    }

    /// Gives the player every chunk from `next` whose audio is ready.
    fn queue_ready_chunks(&mut self) {
        while let Some(Some(audio)) = self.audio.get(self.next) {
            if !audio.is_empty() {
                let mut samples = audio.clone();
                let chunk_secs = self.seconds(samples.len());
                // Blending the chunks avoids clicks between them.
                if let Some(tail) = self.tail.take() {
                    apply_crossfade(&tail.samples, &mut samples);
                }
                let sound = |start_secs| Sound {
                    chunk: self.next,
                    start_secs,
                    chunk_secs,
                };
                let first = sound(0.0);
                if samples.len() > CROSSFADE_SAMPLES {
                    let held_back = samples.split_off(samples.len() - CROSSFADE_SAMPLES);
                    self.tail = Some(Tail {
                        sound: sound(self.seconds(samples.len())),
                        samples: held_back,
                    });
                }
                self.play(first, samples);
            }
            self.next += 1;
        }
        if self.next == self.audio.len() {
            if let Some(tail) = self.tail.take() {
                self.play(tail.sound, tail.samples);
            }
        }
    }

    fn play(&mut self, sound: Sound, samples: Vec<f32>) {
        self.queued.push(sound);
        self.player.append(SamplesBuffer::new(
            NonZero::<u16>::MIN,
            self.sample_rate,
            samples,
        ));
        if let Some(output) = self.output.take() {
            self.mixer.add(output);
        }
    }

    fn seconds(&self, samples: usize) -> f32 {
        samples as f32 / self.sample_rate.get() as f32
    }
}

pub fn join_text<'a>(chunks: impl Iterator<Item = &'a Chunk>) -> String {
    chunks
        .map(|chunk| chunk.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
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

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::mixer::{mixer, MixerSource};

    const RATE: NonZero<u32> = NonZero::new(24_000).unwrap();
    /// Samples in each test chunk: a tenth of a second.
    const CHUNK_SAMPLES: usize = 2_400;

    /// Plays without an audio device: `device` gives the samples it would play.
    struct Fixture {
        playback: Playback,
        device: MixerSource,
    }

    impl Fixture {
        /// Chunks that start a sentence, except those whose text starts with "+".
        fn new(chunks: &[&str], start: usize) -> Self {
            let chunks = chunks
                .iter()
                .map(|text| Chunk {
                    text: text.to_string(),
                    starts_sentence: !text.starts_with('+'),
                })
                .collect();
            let (mixer, device) = mixer(NonZero::<u16>::MIN, RATE);
            Self {
                playback: Playback::new(&mixer, chunks, start),
                device,
            }
        }

        /// Synthesizes every missing chunk. Each sample of chunk `i` is
        /// `level(i)`, which shows in the output which chunk plays.
        fn synthesize_all(&self) {
            while let Some(chunk) = self.playback.missing_chunk() {
                self.synthesize(chunk);
            }
        }

        fn synthesize(&self, chunk: usize) {
            self.playback
                .insert(chunk, vec![level(chunk); CHUNK_SAMPLES], RATE);
        }

        /// Plays `chunks` chunks' worth of audio, and returns the last sample.
        fn play(&mut self, chunks: f32) -> f32 {
            let samples = (chunks * CHUNK_SAMPLES as f32) as usize;
            (0..samples).fold(0.0, |_, _| self.device.next().unwrap_or(0.0))
        }

        /// Plays `chunks` chunks' worth of audio, and returns whether all of it
        /// was silent.
        fn is_silent(&mut self, chunks: f32) -> bool {
            let samples = (chunks * CHUNK_SAMPLES as f32) as usize;
            (0..samples).fold(true, |silent, _| {
                self.device.next().unwrap_or(0.0) == 0.0 && silent
            })
        }

        fn chunk(&self) -> usize {
            self.playback.position().chunk
        }
    }

    fn level(chunk: usize) -> f32 {
        (chunk + 1) as f32 / 10.0
    }

    fn assert_plays(fixture: &mut Fixture, chunk: usize) {
        let heard = fixture.play(0.5);
        assert!(
            (heard - level(chunk)).abs() < 1e-3,
            "heard {heard}, expected chunk {chunk}"
        );
        assert_eq!(fixture.chunk(), chunk);
    }

    #[test]
    fn plays_every_chunk_in_order_and_finishes() {
        let mut f = Fixture::new(&["A.", "B."], 0);
        f.synthesize_all();
        assert_plays(&mut f, 0);
        assert!(!f.playback.is_finished());
        f.play(0.5);
        assert_plays(&mut f, 1);
        f.play(1.0);
        assert!(f.playback.is_finished());
        assert_eq!(f.chunk(), 1);
    }

    #[test]
    fn crossfades_keep_the_length_of_the_audio() {
        let mut f = Fixture::new(&["A.", "B.", "C."], 0);
        f.synthesize_all();
        let heard = (0..4 * CHUNK_SAMPLES)
            .filter(|_| f.device.next().unwrap_or(0.0) != 0.0)
            .count();
        assert_eq!(heard, 3 * CHUNK_SAMPLES - 2 * CROSSFADE_SAMPLES);
    }

    #[test]
    fn progress_runs_through_the_chunk() {
        let mut f = Fixture::new(&["A."], 0);
        f.synthesize_all();
        assert_eq!(f.playback.position().progress, 0.0);
        f.play(0.5);
        let progress = f.playback.position().progress;
        assert!((progress - 0.5).abs() < 0.1, "{progress}");
        // The end of the chunk is a sound of its own, and still counts as the end.
        f.play(0.45);
        let progress = f.playback.position().progress;
        assert!(progress > 0.85, "{progress}");
    }

    #[test]
    fn skips_back_and_forward_by_sentence() {
        let mut f = Fixture::new(&["A.", "B,", "+b.", "C."], 0);
        f.synthesize_all();
        f.playback.skip(SentenceSkip::Next);
        assert_plays(&mut f, 1);
        // From the second part of B, the previous sentence is A...
        f.play(1.0);
        assert_eq!(f.chunk(), 2);
        f.playback.skip(SentenceSkip::Previous);
        assert_plays(&mut f, 0);
        // ...and the next sentence after B is C.
        f.playback.skip(SentenceSkip::Next);
        f.playback.skip(SentenceSkip::Next);
        assert_plays(&mut f, 3);
        f.playback.skip(SentenceSkip::Previous);
        assert_plays(&mut f, 1);
    }

    #[test]
    fn skipping_back_in_the_first_sentence_plays_it_again() {
        let mut f = Fixture::new(&["A,", "+a.", "B."], 0);
        f.synthesize_all();
        f.play(1.5);
        assert_eq!(f.chunk(), 1);
        f.playback.skip(SentenceSkip::Previous);
        assert_plays(&mut f, 0);
    }

    #[test]
    fn the_last_sentence_has_no_next_one() {
        let mut f = Fixture::new(&["A.", "B.", "+b."], 0);
        f.synthesize_all();
        assert!(f.playback.position().has_next_sentence);
        f.playback.skip(SentenceSkip::Next);
        assert!(!f.playback.position().has_next_sentence);
        f.play(0.5);
        f.playback.skip(SentenceSkip::Next);
        assert_plays(&mut f, 1 + 1);
    }

    #[test]
    fn a_skip_keeps_a_paused_playback_paused() {
        let mut f = Fixture::new(&["A.", "B."], 0);
        f.synthesize_all();
        f.playback.set_paused(true);
        f.playback.skip(SentenceSkip::Next);
        assert!(f.is_silent(2.0));
        assert_eq!(f.chunk(), 1, "the position already shows the new sentence");
        f.playback.set_paused(false);
        assert_plays(&mut f, 1);
    }

    #[test]
    fn a_skip_past_the_synthesized_text_waits_for_its_audio() {
        let mut f = Fixture::new(&["A.", "B.", "C."], 0);
        f.synthesize(0);
        // B is being synthesized when the user skips past it.
        f.playback.skip(SentenceSkip::Next);
        f.playback.skip(SentenceSkip::Next);
        assert_eq!(f.chunk(), 2);
        f.synthesize(1);
        assert!(f.is_silent(1.0), "B was skipped");
        assert_eq!(f.playback.missing_chunk(), Some(2));
        assert!(!f.playback.is_finished());
        f.synthesize(2);
        assert_plays(&mut f, 2);
        // B is ready for a skip back.
        f.playback.skip(SentenceSkip::Previous);
        assert_plays(&mut f, 1);
    }

    #[test]
    fn a_late_chunk_does_not_move_the_position_early() {
        let mut f = Fixture::new(&["A.", "B."], 0);
        f.synthesize(0);
        f.play(2.0);
        assert_eq!(f.chunk(), 0);
        assert!(!f.playback.is_finished());
        f.synthesize(1);
        assert_plays(&mut f, 1);
    }

    #[test]
    fn silent_sentences_are_skipped_over() {
        let mut f = Fixture::new(&["A.", "***", "B."], 0);
        f.synthesize(0);
        f.playback.insert(1, Vec::new(), RATE);
        f.synthesize(2);
        f.playback.skip(SentenceSkip::Next);
        assert_plays(&mut f, 2);
        f.playback.skip(SentenceSkip::Previous);
        assert_plays(&mut f, 0);
    }

    #[test]
    fn silent_chunks_at_the_end_keep_the_end_of_the_speech() {
        let mut f = Fixture::new(&["A.", "***"], 0);
        f.synthesize(0);
        f.playback.insert(1, Vec::new(), RATE);
        let heard = (0..2 * CHUNK_SAMPLES)
            .filter(|_| f.device.next().unwrap_or(0.0) != 0.0)
            .count();
        assert_eq!(heard, CHUNK_SAMPLES);
        assert!(f.playback.is_finished());
    }

    #[test]
    fn starts_in_the_middle_and_can_go_back() {
        let mut f = Fixture::new(&["A.", "B.", "C."], 1);
        f.synthesize_all();
        assert_plays(&mut f, 1);
        assert_eq!(
            f.playback.synthesized().partial_text.as_deref(),
            Some("B. C.")
        );
        f.playback.skip(SentenceSkip::Previous);
        assert_eq!(f.playback.missing_chunk(), Some(0));
        f.synthesize_all();
        assert_plays(&mut f, 0);
        // B and C play after it without being synthesized again.
        assert_eq!(f.playback.missing_chunk(), None);
        let synthesized = f.playback.synthesized();
        assert_eq!(synthesized.partial_text, None);
        assert_eq!(synthesized.samples.len(), 3 * CHUNK_SAMPLES);
        assert_eq!(synthesized.samples[0], level(0));
    }

    #[test]
    fn a_stop_is_final() {
        let mut f = Fixture::new(&["A.", "B."], 0);
        f.synthesize(0);
        f.playback.stop();
        // Synthesis and clicks can still arrive.
        f.synthesize(1);
        f.playback.skip(SentenceSkip::Next);
        f.playback.skip(SentenceSkip::Previous);
        assert!(f.is_silent(2.0));
    }
}
