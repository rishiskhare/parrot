# Contributing to Parrot

Thank you for your interest in contributing to Parrot! This guide will help you get started with contributing to this open source text-to-speech application.

## 📖 Philosophy

Parrot aims to be the most forkable text-to-speech app. The goal is to create both a useful tool and a foundation for others to build upon—a well-patterned, simple codebase that serves the community. We prioritize:

- **Simplicity**: Clear, maintainable code over clever solutions
- **Extensibility**: Make it easy for others to fork and customize
- **Privacy**: Keep everything local and offline
- **Accessibility**: Free tooling that belongs in everyone's hands

## 🚀 Getting Started

### Prerequisites

Before you begin, ensure you have the following installed:

- [Rust](https://rustup.rs/) via rustup. The repo's `rust-toolchain.toml` pins the version, and rustup installs it on the first `cargo` command.
- [Bun](https://bun.sh/), at the version in `package.json`'s `packageManager` field
- The [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your platform

On Linux, also install:

```bash
# Ubuntu/Debian
sudo apt update
sudo apt install build-essential libasound2-dev pkg-config libssl-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libgtk-layer-shell0 libgtk-layer-shell-dev patchelf

# Fedora/RHEL
sudo dnf groupinstall "Development Tools"
sudo dnf install alsa-lib-devel pkgconf openssl-devel \
  gtk3-devel webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel \
  gtk-layer-shell gtk-layer-shell-devel

# Arch Linux
sudo pacman -S base-devel alsa-lib pkgconf openssl \
  gtk3 webkit2gtk-4.1 libappindicator-gtk3 librsvg gtk-layer-shell
```

### Setting Up Your Development Environment

1. **Fork the repository** on GitHub

2. **Clone your fork**:

   ```bash
   git clone git@github.com:YOUR_USERNAME/parrot.git
   cd parrot
   ```

3. **Add upstream remote**:

   ```bash
   git remote add upstream git@github.com:rishiskhare/parrot.git
   ```

4. **Install dependencies**:

   ```bash
   bun install
   ```

5. **Run in development mode**:
   ```bash
   bun run tauri dev
   ```

No model download is required for development. On first launch, Parrot prompts you to download the TTS model (~200 MB) in the app.

### Understanding the Codebase

Parrot follows a clean architecture pattern:

**Backend (Rust - `src-tauri/src/`):**

- `lib.rs` - Main application entry point with Tauri setup
- `managers/tts.rs` - Streaming TTS synthesis and audio playback
- `managers/model.rs` - Model download, extraction, and lifecycle
- `managers/history.rs` - Utterance storage and retention
- `audio_toolkit/` - Audio device enumeration and resampling
- `commands/` - Tauri command handlers for frontend communication
- `shortcut/` - Global keyboard shortcut handling
- `settings.rs` - Application settings management

**Frontend (React/TypeScript - `src/`):**

- `App.tsx` - Main application component
- `components/settings/` - Settings UI
- `stores/settingsStore.ts` - Zustand state management
- `bindings.ts` - Tauri command type bindings

## 🐛 Reporting Bugs

### Before Submitting a Bug Report

1. **Search existing issues** at [github.com/rishiskhare/parrot/issues](https://github.com/rishiskhare/parrot/issues)
2. **Try the latest release** to see if the issue has been fixed
3. **Set Log Level to Debug** in Settings → Advanced, reproduce the issue, and find the log file under Log Directory in Settings → About

### Submitting a Bug Report

When creating a bug report, please include:

**System Information:**

- App version (found in settings or about section)
- Operating System (e.g., macOS 14.1, Windows 11, Ubuntu 22.04)
- CPU (e.g., Apple M2, Intel i7-12700K, AMD Ryzen 7 5800X)
- GPU (e.g., Apple M2 GPU, NVIDIA RTX 4080, Intel UHD Graphics)

**Bug Details:**

- Clear description of the bug
- Steps to reproduce
- Expected behavior
- Actual behavior
- Screenshots or logs if applicable
- Relevant lines from the log file

Use the [Bug Report template](.github/ISSUE_TEMPLATE/bug_report.md) when creating an issue.

## 💡 Suggesting Features

Feature ideas belong in GitHub Issues. Use the [Feature Request template](.github/ISSUE_TEMPLATE/feature_request.md) so bugs stay easy to scan.

### Before Suggesting a Feature

1. **Search existing issues** at [github.com/rishiskhare/parrot/issues](https://github.com/rishiskhare/parrot/issues) (open and closed)

### Submitting a Feature Request

1. Open a new issue with the Feature Request template
2. Describe your idea including:
   - The problem you're trying to solve
   - Your proposed solution
   - Any alternatives you've considered
   - How it fits with Parrot's philosophy

## 🔧 Making Code Contributions

### Before You Start

**This is critical:** Before writing any code, please do the following:

1. **Search existing issues and PRs** - Check both open AND closed issues and pull requests. Someone may have already addressed this, or there may be a reason it was closed.
   - [Open issues](https://github.com/rishiskhare/parrot/issues)
   - [Closed issues](https://github.com/rishiskhare/parrot/issues?q=is%3Aissue+is%3Aclosed)
   - [Open PRs](https://github.com/rishiskhare/parrot/pulls)
   - [Closed PRs](https://github.com/rishiskhare/parrot/pulls?q=is%3Apr+is%3Aclosed)

2. **If something was previously closed** - If you want to revisit a closed issue or PR, you need to:
   - Provide a strong argument for why it should be reconsidered
   - Link to the original issue or PR in your description

3. **Get community feedback for features** - PRs that build on an existing issue are **much more likely to be merged**. Open or link an issue first. This helps keep Parrot focused without becoming bloated.

Community feedback is essential to keeping Parrot the best it can be for everyone. It helps prioritize what matters most and prevents feature creep.

### Development Workflow

1. **Create a feature branch**:

   ```bash
   git checkout -b feature/your-feature-name
   # or
   git checkout -b fix/your-bug-fix
   ```

2. **Make your changes**:
   - Write clean, maintainable code
   - Follow existing code style and patterns
   - Add comments for complex logic
   - Keep commits focused and atomic

3. **Test thoroughly**:
   - Test on your target platform(s)
   - Verify existing functionality still works
   - Test edge cases and error conditions
   - Check the log file to verify TTS and overlay behavior

4. **Commit your changes**:

   ```bash
   git add .
   git commit -m "feat: add your feature description"
   # or
   git commit -m "fix: describe the bug fix"
   ```

   Use conventional commit messages:
   - `feat:` for new features
   - `fix:` for bug fixes
   - `docs:` for documentation changes
   - `refactor:` for code refactoring
   - `test:` for test additions/changes
   - `chore:` for maintenance tasks

5. **Keep your fork updated**:

   ```bash
   git fetch upstream
   git rebase upstream/main
   ```

6. **Push to your fork**:

   ```bash
   git push origin feature/your-feature-name
   ```

7. **Create a Pull Request**:
   - Go to the [Parrot repository](https://github.com/rishiskhare/parrot)
   - Click "New Pull Request"
   - Select your fork and branch
   - Fill out the PR template completely, including:
     - Clear description of changes
     - Links to related issues
     - How you tested the changes
     - Screenshots/videos if applicable
     - Breaking changes (if any)

   **Remember:** PRs that fix a reported issue or build on an existing feature request are prioritized. Link the issue in your PR. It is not required, but it helps the PR get merged faster.

### AI Assistance Disclosure

**AI-assisted PRs are welcome!** Use whatever tools help you contribute, just be upfront about it.

In your PR description, please include:

- Whether AI was used (yes/no)
- Which tools were used (e.g., "Claude Code", "GitHub Copilot", "ChatGPT")
- How extensively it was used (e.g., "generated boilerplate", "helped debug", "wrote most of the code")

### Code Style Guidelines

**Rust:**

- Follow standard Rust formatting (`cargo fmt`)
- Run `cargo clippy` and address warnings
- Use descriptive variable and function names
- Add doc comments for public APIs
- Handle errors explicitly (avoid unwrap in production code)

**TypeScript/React:**

- Use TypeScript strictly, avoid `any` types
- Follow React hooks best practices
- Use functional components
- Keep components small and focused
- Use Tailwind CSS for styling

**General:**

- Write self-documenting code
- Add comments for non-obvious logic
- Keep functions small and single-purpose
- Prioritize readability over cleverness

### Testing Your Changes

**Manual Testing:**

- Run the app in development mode: `bun run tauri dev`
- Set Log Level to Debug and check the log file
- Verify on multiple platforms if possible
- Test with different output audio devices
- Try various text inputs and voices

**Building for Production:**

```bash
bun run tauri build
```

Test the production build to ensure it works as expected.

**Linting and Formatting:**

```bash
bun run lint          # ESLint
bun run lint:fix      # ESLint with auto-fix
bun run typecheck     # TypeScript
bun run format        # Prettier + cargo fmt
bun run format:check  # Check formatting without changes
cd src-tauri && cargo clippy --workspace --all-targets -- -D warnings
cd src-tauri && cargo test --workspace
```

**Git hooks:** `bun install` sets up a pre-commit hook (Lefthook) that checks formatting and lint on the files you're committing. If it fails, run `bun run format` or fix the lint errors, then commit again. To skip it for one commit, use `git commit --no-verify`; CI still runs every check.

Run these before submitting a pull request. CI runs them too, along with the Playwright tests and `cargo deny check` for dependency advisories and licenses.

**Updating Tauri:**

Tauri's npm packages (`@tauri-apps/*`) and Rust crates (`tauri`, `tauri-plugin-*`) must stay on the same major.minor version, or `tauri build` fails. Update both sides in one change and run `bun run check:tauri-versions`.

## 📝 Documentation Contributions

Documentation improvements are highly valued! You can contribute by:

- Improving README.md or this CONTRIBUTING.md
- Adding code comments and doc comments
- Creating tutorials or guides
- Improving error messages
- Updating the project website content

## 🤝 Community Guidelines

- **Be respectful and inclusive** - We welcome contributors of all skill levels
- **Be patient** - This is maintained by a small team, responses may take time
- **Be constructive** - Focus on solutions and improvements
- **Be collaborative** - Help others and share knowledge
- **Search first** - Check existing issues before creating new ones

## 🎯 Good First Issues

Look for issues labeled `good first issue` or `help wanted` if you're new to the project. These are typically:

- Well-defined and scoped
- Good for learning the codebase
- Mentor support available

## 📞 Getting Help

- **Issues**: File bugs and questions at [GitHub Issues](https://github.com/rishiskhare/parrot/issues)

## 📜 License

By contributing to Parrot, you agree that your contributions will be licensed under the MIT License. See [LICENSE](LICENSE) for details.

---

**Thank you for contributing to Parrot!** Your efforts help make private, on-device text-to-speech more accessible and extensible for everyone.

## Adding a TTS model family

Each kind of model (e.g. Kokoro) lives in `src-tauri/src/model_families/`. To add one:

1. Implement the engine in `src-tauri/crates/tts-rs/src/engines/` (load + synthesize to `SynthesisResult`).
2. Add a variant to `EngineType` in `src-tauri/src/managers/model.rs`.
3. Add `src-tauri/src/model_families/<family>.rs` implementing `ModelFamily`:
   - `detect` returns the models it can run from a Hugging Face repo's file list (empty if none),
   - `load` returns a `Box<dyn SpeechEngine>`.
4. List it in `FAMILIES` in `src-tauri/src/model_families/mod.rs`.

Downloads, playback, history and the Models page then work for the new family without further changes. The `add_huggingface_model` command can import a repo for any listed family; the Models page has no input for it yet.
