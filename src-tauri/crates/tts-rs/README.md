# tts-rs

A Rust library for text-to-speech synthesis using the [Kokoro](https://huggingface.co/hexgrad/Kokoro-82M) neural TTS model via ONNX inference.

## Features

- **Kokoro TTS engine** — natural-sounding neural speech via ONNX Runtime
- **Multiple voices** — 54 voices across 9 languages (English US & UK, Spanish, French, Hindi, Italian, Japanese, Portuguese Brazilian, Chinese Mandarin)
- **CPU-only** — no GPU required; runs efficiently on any modern CPU

## Installation

```toml
[dependencies]
tts-rs = { path = "crates/tts-rs", features = ["kokoro"] }
```

### Available Features

| Feature  | Description              | Dependencies            |
| -------- | ------------------------ | ----------------------- |
| `kokoro` | Kokoro neural TTS (ONNX) | `ort`, `ndarray`, `zip` |

No features are enabled by default. You must opt in explicitly.

## Model Files

Put one Kokoro-82M v1.0 ONNX model and the voice pack in the same directory, and pass that directory to `load_model`:

| File              | Size   | Source                                                                                                                                         |
| ----------------- | ------ | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `*.onnx`          | 170 MB | `onnx/model_uint8.onnx` from [onnx-community/Kokoro-82M-v1.0-ONNX](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) (8-bit weights) |
| `voices-v1.0.bin` | 27 MB  | [thewh1teagle/kokoro-onnx `model-files-v1.0`](https://github.com/thewh1teagle/kokoro-onnx/releases/tag/model-files-v1.0)                        |

## Usage

```rust
use std::path::Path;
use tts_rs::engines::kokoro::{KokoroEngine, KokoroInferenceParams};
use tts_rs::SynthesisEngine;

let mut engine = KokoroEngine::new();
engine.load_model(Path::new("models/kokoro"))?;

let params = KokoroInferenceParams {
    voice: "af_heart".to_string(),
    speed: 1.0,
};
let result = engine.synthesize("Hello, world!", Some(params))?;
// result.samples is mono f32 PCM at result.sample_rate (24 kHz)
```

## Acknowledgements

This library is derived from [transcribe-rs](https://github.com/cjpais/transcribe-rs) by
[CJ Pais](https://github.com/cjpais), which was itself built as the inference backend for the
[Handy](https://github.com/cjpais/handy) project. The original library supported multiple
speech-to-text (ASR) engines; this fork removes those entirely and repurposes the codebase
to focus exclusively on Kokoro TTS synthesis.

The ONNX model is exported by [onnx-community](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX),
and the voice pack comes from [thewh1teagle/kokoro-onnx](https://github.com/thewh1teagle/kokoro-onnx).
The underlying TTS model is [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) by [hexgrad](https://huggingface.co/hexgrad).

## License

[MIT](LICENSE)
