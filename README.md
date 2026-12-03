<div align="center">

<img src="parrot.webp" alt="Parrot" width="120" />

# Parrot

**Select text in any app, press a shortcut, and hear it read aloud. Free, offline, and private.**

![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)
![License](https://img.shields.io/badge/license-MIT-red)
![GitHub Downloads (all assets, all releases)](https://img.shields.io/github/downloads/rishiskhare/parrot/total)

[Download](https://tryparrot.vercel.app/) · [Hear a sample](https://drive.google.com/file/d/10nEemc1hR_0yckWwOrvKcle3hOjsCx5n/view?usp=sharing)

</div>

## How it works

1. Select text in any app.
2. Press `Option+Space` on macOS or `Ctrl+Space` on Windows and Linux.
3. Parrot reads it aloud. Press the shortcut again to stop.

Speech is generated on your computer by [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M), a ~200 MB model that runs on any modern CPU. Your text never leaves your device.

## Install

Download Parrot for macOS (13.4 or later, Apple Silicon), Windows, or Linux from the [Parrot website](https://tryparrot.vercel.app/). On first launch, Parrot downloads the speech model (~200 MB); after that it works offline.

On macOS, Parrot asks for Accessibility permission, which it needs to copy the text you select.

## Languages and voices

Parrot speaks English (US and UK), Spanish, French, Hindi, Italian, Japanese, Brazilian Portuguese, and Mandarin Chinese, with 54 voices. The voice follows your language setting, or pick one in **Settings → General**.

<details>
<summary>All voices</summary>

| Language               | Female voices                                                              | Male voices                                                |
| ---------------------- | -------------------------------------------------------------------------- | ---------------------------------------------------------- |
| English (US)           | Alloy, Aoede, Bella, Heart, Jessica, Kore, Nicole, Nova, River, Sarah, Sky | Adam, Echo, Eric, Fenrir, Liam, Michael, Onyx, Puck, Santa |
| English (UK)           | Alice, Emma, Isabella, Lily                                                | Daniel, Fable, George, Lewis                               |
| Spanish                | Dora                                                                       | Alex, Santa                                                |
| French                 | Siwis                                                                      | -                                                          |
| Hindi                  | Alpha, Beta                                                                | Omega, Psi                                                 |
| Italian                | Sara                                                                       | Nicola                                                     |
| Japanese               | Alpha, Gongitsune, Nezumi, Tebukuro                                        | Kumo                                                       |
| Portuguese (Brazilian) | Dora                                                                       | Alex, Santa                                                |
| Chinese (Mandarin)     | Xiaobei, Xiaoni, Xiaoxiao, Xiaoyi                                          | Yunjian, Yunxi, Yunxia, Yunyang                            |

</details>

## Shortcuts

| Action                       | macOS          | Windows / Linux |
| ---------------------------- | -------------- | --------------- |
| Speak selected text, or stop | `Option+Space` | `Ctrl+Space`    |

To pause and resume speech, turn on the pause shortcut (`Option+P` on macOS, `Alt+P` on Windows and Linux) in **Settings → General**. You can change any shortcut there.

## Linux

On Wayland, set up the shortcut in your desktop environment: bind a key to run this command, which starts or stops speaking.

```sh
pkill -USR2 -n parrot
```

<details>
<summary>GNOME, KDE, Sway, and Hyprland examples</summary>

- **GNOME:** Settings > Keyboard > Keyboard Shortcuts > Custom Shortcuts, add a shortcut with the command `pkill -USR2 -n parrot`
- **KDE Plasma:** System Settings > Shortcuts > Custom Shortcuts, create a **Command/URL** shortcut with `pkill -USR2 -n parrot`
- **Sway / i3:** `bindsym $mod+o exec pkill -USR2 -n parrot`
- **Hyprland:** `bind = $mainMod, O, exec, pkill -USR2 -n parrot`

</details>

<details>
<summary>Troubleshooting</summary>

- The speaking overlay is off by default on Linux (Settings → Advanced → Show Overlay) because some compositors treat it as the active window and steal focus.
- If the app fails to start, try setting `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
- If you see `error while loading shared libraries: libgtk-layer-shell.so.0`, install `libgtk-layer-shell0` (Ubuntu/Debian) or `gtk-layer-shell` (Fedora, Arch).

</details>

## Contributing

Bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) to build Parrot from source.

## Credits and license

Parrot is a fork of [Handy](https://github.com/cjpais/Handy) by [CJ Pais](https://github.com/cjpais) (© 2025 CJ Pais). Speech synthesis uses [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M). Parrot and Handy are both released under the [MIT License](LICENSE).
