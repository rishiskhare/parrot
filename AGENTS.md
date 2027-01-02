# Working on Parrot

Parrot is a local text-to-speech app: Rust and Tauri in `src-tauri/`, React in `src/`. [README.md](README.md#build-from-source) explains how to build it.

## Verify every change

Prove that a change works before you call it done.

1. Run `bun run verify`. It runs lint, type checks, the build, formatting, UI tests, Rust tests and Clippy, and stops at the first failure. It needs `espeak-ng` on the PATH and Playwright's Chromium, which `bunx playwright install chromium` installs.
2. If the change can affect the running app, also run `bun run verify:app`, described below.
3. After changing dependencies, run `cargo deny check` in `src-tauri/`. After changing workflows, run `actionlint`.
4. Report what you ran and what it showed. Name anything you couldn't check.

## Check the running app

`bun run verify:app` builds a separate copy of Parrot, uses it the way a user does, and saves logs and screenshots. It takes about 4 minutes after the first build. It doesn't change the user's own Parrot, and it copies that Parrot's speech models or downloads them once.

- **On Linux**, it runs on its own virtual screen and speakers, so it works in a cloud session and never disturbs a desktop. Run it before you push.
- **On macOS**, it takes over the keyboard and speakers, so warn the user first. The app that runs the command needs the Accessibility permission.
- `bun run verify:app -g history` runs only the checks with "history" in their name.
- `bun scripts/verify-app/control.ts --help` lists the commands for trying one thing by hand, such as a change that no check covers yet.
- When a change adds behavior, add a check for it to [app.spec.ts](scripts/verify-app/app.spec.ts).
- The checks and `control.ts` find controls by their accessible role and name, so give each new control both.
- The checks don't cover the tray menu, how speech sounds, first-run setup, recording a shortcut, updates, Wayland or Windows. On macOS they don't cover dragging the overlay, or creating a voice and its microphone permission. On Linux they don't cover the pause shortcut, which Parrot doesn't have there.
- Only one worktree can run it at a time.

On Linux, it also needs these packages (Ubuntu/Debian): `sudo apt install xvfb openbox dbus-daemon pulseaudio libasound2-plugins xdotool`. The `espeak-ng` on the PATH must be version 1.52, and Ubuntu 24.04 has 1.51. The [build-espeak-ng action](.github/actions/build-espeak-ng/action.yml) shows how to build it.

## Rules for checks

- For a bug fix, first write a test that fails because of the bug.
- See every new check fail once: break the code on purpose, then restore it.
- Never weaken, skip or retry a check to make it pass. Fix the cause, or report it.

## Rules for code

- `src/bindings.ts` is generated from the Rust commands. Run `bun run tauri dev` to update it instead of editing it.
- Update Tauri's npm packages and Rust crates together. Their major and minor versions must match, or release builds fail.
