//! Speed control shared by the model families: they render at their natural
//! speed, and other speeds are time-stretched.

use std::num::{NonZeroU16, NonZeroU32};

/// Changes the tempo of mono audio by `tempo` without changing its pitch
/// (WSOLA). Audio too short for one analysis frame is returned unchanged.
pub fn time_stretch(samples: Vec<f32>, sample_rate: u32, tempo: f32) -> Result<Vec<f32>, String> {
    if tempo == 1.0 {
        return Ok(samples);
    }
    let sample_rate = NonZeroU32::new(sample_rate).ok_or("the sample rate is zero")?;
    let mut stretcher =
        wsola::TimeStretch::new(sample_rate, NonZeroU16::MIN).map_err(|e| e.to_string())?;
    stretcher.set_tempo(tempo);
    stretcher.push(&samples);
    stretcher.set_draining();
    let mut out = Vec::with_capacity((samples.len() as f32 / tempo) as usize);
    let mut buf = vec![0.0; stretcher.min_output_buff_size()];
    loop {
        match stretcher.pull(&mut buf) {
            Ok(0) | Err(wsola::Error::NotEnoughInput) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(if out.is_empty() { samples } else { out })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RATE: u32 = 24_000;

    fn sine(seconds: f32) -> Vec<f32> {
        let len = (SAMPLE_RATE as f32 * seconds) as usize;
        (0..len)
            .map(|i| (i as f32 * 220.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin())
            .collect()
    }

    fn stretched_seconds(seconds: f32, tempo: f32) -> f32 {
        let out = time_stretch(sine(seconds), SAMPLE_RATE, tempo).unwrap();
        out.len() as f32 / SAMPLE_RATE as f32
    }

    #[test]
    fn time_stretch_halves_duration_at_2x() {
        let seconds = stretched_seconds(1.0, 2.0);
        assert!((seconds - 0.5).abs() <= 0.01, "got {seconds}s");
    }

    #[test]
    fn time_stretch_doubles_duration_at_half_speed() {
        let seconds = stretched_seconds(1.0, 0.5);
        assert!((seconds - 2.0).abs() <= 0.02, "got {seconds}s");
    }

    #[test]
    fn time_stretch_keeps_audio_at_normal_speed_or_too_short_to_stretch() {
        let input = sine(1.0);
        assert_eq!(
            time_stretch(input.clone(), SAMPLE_RATE, 1.0).unwrap(),
            input
        );
        let short = sine(0.01);
        assert_eq!(
            time_stretch(short.clone(), SAMPLE_RATE, 2.0).unwrap(),
            short
        );
    }
}
