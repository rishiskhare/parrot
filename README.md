<div align="center">

<img src="parrot.webp" alt="Parrot" width="120" />

# Parrot

**Select text in any app, press a shortcut, and hear it read aloud. Free, offline, and private.**

![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)
![License](https://img.shields.io/badge/license-MIT-blue)
![GitHub Downloads (all assets, all releases)](https://img.shields.io/github/downloads/rishiskhare/parrot/total)

[Download](https://tryparrot.vercel.app/) · [Hear a sample](https://drive.google.com/file/d/10nEemc1hR_0yckWwOrvKcle3hOjsCx5n/view?usp=sharing)

</div>

## How it works

1. Select text in any app.
2. Press `Option+Space` on macOS or `Ctrl+Space` on Windows and Linux.
3. Parrot reads it aloud. Press the shortcut again to stop.

You can change the shortcut, or turn on a pause/resume shortcut (`Option+P` on macOS, `Alt+P` on Windows), in **Settings → General**.

Speech is generated on your computer by [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M), a ~200 MB model that runs on any modern CPU. Your text never leaves your device.

## Install

Download Parrot from the [Parrot website](https://tryparrot.vercel.app/). On first launch, it downloads the speech model once. After that, it works offline.

### macOS

Requires macOS 13.4 or later on Apple Silicon. Parrot asks for Accessibility permission, which it needs to copy the text you select.

### Windows

The installer isn't code-signed yet, so Windows may stop it from running:

- **"Windows protected your PC":** click **More info**, then **Run anyway**.
- **Smart App Control is on** (Windows Security → App & browser control): Windows blocks the installer with no way to run it. Parrot can't be installed on that PC until the installer is signed.

### Linux

Requires glibc 2.38 or later (for example, Ubuntu 24.04 or Fedora 39 and later).

On Wayland, set up the shortcut in your desktop environment: bind a key to run this command, which starts or stops speaking.

```sh
pkill -USR2 -n parrot
```

Don't bind `pkill -USR1`. WebKitGTK, the web engine inside Parrot, uses that signal internally.

<details>
<summary>GNOME, KDE, Sway, and Hyprland examples</summary>

- **GNOME:** Settings → Keyboard → Keyboard Shortcuts → Custom Shortcuts, add a shortcut with the command `pkill -USR2 -n parrot`
- **KDE Plasma:** System Settings → Shortcuts → Custom Shortcuts, create a **Command/URL** shortcut with `pkill -USR2 -n parrot`
- **Sway / i3:** `bindsym $mod+o exec pkill -USR2 -n parrot`
- **Hyprland:** `bind = $mainMod, O, exec, pkill -USR2 -n parrot`

</details>

<details>
<summary>Troubleshooting</summary>

- The speaking overlay is off by default on Linux (Settings → Advanced → Show Overlay) because some compositors treat it as the active window and steal focus.
- If you see `error while loading shared libraries: libgtk-layer-shell.so.0`, install `libgtk-layer-shell0` (Ubuntu/Debian) or `gtk-layer-shell` (Fedora, Arch).

</details>

## Languages and voices

Parrot speaks English (US and UK), Spanish, French, Hindi, Italian, Japanese, Brazilian Portuguese, and Mandarin Chinese, with 54 voices. It picks a voice for your system language automatically, or choose a language or voice in **Settings → General**.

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

## Contributing

Bug reports and pull requests are welcome. [Open an issue](https://github.com/rishiskhare/parrot/issues), or see [CONTRIBUTING.md](CONTRIBUTING.md) to build Parrot from source.

## Credits and license

Parrot is a fork of [Handy](https://github.com/cjpais/Handy) by [CJ Pais](https://github.com/cjpais) (© 2025 CJ Pais). Speech synthesis uses [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M). Parrot and Handy are both released under the [MIT License](LICENSE).
