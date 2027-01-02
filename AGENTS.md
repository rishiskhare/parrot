# Working on Parrot

Parrot is a local text-to-speech app: Rust and Tauri in `src-tauri/`, React in `src/`. [README.md](README.md#build-from-source) explains how to build it.

## Verify every change

Prove that a change works before you call it done.

1. Run `bun run verify`. It runs lint, type checks, the build, formatting, UI tests, Rust tests and Clippy, and stops at the first failure. It needs `espeak-ng` on the PATH and Playwright's Chromium, which `bunx playwright install chromium` installs.
2. If the change can affect the running app, also run `bun run verify:app`, described below.
3. After changing dependencies, run `cargo deny check` in `src-tauri/`. After changing workflows, run `actionlint`.
4. Report what you ran and what it showed. Name anything you couldn't check.

## Check the running app

`bun run verify:app` builds a separate copy of Parrot, uses it the way a user does, and saves logs and screenshots. It doesn't change the user's own Parrot. It takes over the keyboard and speakers for about 3 minutes, so warn the user first.

- `bun run verify:app -g history` runs only the checks with "history" in their name.
- `bun scripts/verify-app/control.ts --help` lists the commands for trying one thing by hand, such as a change that no check covers yet.
- When a change adds behavior, add a check for it to [app.spec.ts](scripts/verify-app/app.spec.ts).
- The checks and `control.ts` find controls by their accessible role and name, so give each new control both.
- The checks don't cover the tray menu, dragging the overlay, how speech sounds, first-run setup, recording a shortcut, updates, Linux or Windows.

It needs macOS. The app that runs the command needs the Accessibility permission, and the user's own Parrot must have the Kokoro-82M and Phonon-31M models. Only one worktree can run it at a time.

## Rules for checks

- For a bug fix, first write a test that fails because of the bug.
- See every new check fail once: break the code on purpose, then restore it.
- Never weaken, skip or retry a check to make it pass. Fix the cause, or report it.

## Rules for code

- `src/bindings.ts` is generated from the Rust commands. Run `bun run tauri dev` to update it instead of editing it.
- Update Tauri's npm packages and Rust crates together. Their major and minor versions must match, or release builds fail.
