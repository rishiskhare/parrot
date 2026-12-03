//! Audio output devices and WAV files.

use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait};
use hound::{WavSpec, WavWriter};
use log::debug;
use std::path::Path;

/// An output device as the system names it.
pub struct OutputDevice {
    pub index: String,
    pub name: String,
}

/// Lists the output devices of the default audio host, the one playback uses.
pub fn list_output_devices() -> Result<Vec<OutputDevice>> {
    let devices = cpal::default_host().output_devices()?;
    Ok(devices
        .enumerate()
        .map(|(index, device)| OutputDevice {
            index: index.to_string(),
            name: device
                .description()
                .map(|d| d.name().to_string())
                .unwrap_or_else(|_| "Unknown".into()),
        })
        .collect())
}

/// Saves mono samples as a 16-bit WAV file.
pub fn save_wav_file<P: AsRef<Path>>(
    file_path: P,
    samples: &[f32],
    sample_rate: u32,
) -> Result<()> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };

    let mut writer = WavWriter::create(file_path.as_ref(), spec)?;
    for sample in samples {
        writer.write_sample((sample * i16::MAX as f32) as i16)?;
    }
    writer.finalize()?;
    debug!("Saved WAV file: {:?}", file_path.as_ref());
    Ok(())
}
