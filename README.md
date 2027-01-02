<div align="center">

<img src="Parrot-banner.png" alt="Select text, press Option+Space, and Parrot reads it aloud" width="100%" />

# Parrot

**Parrot is a free, offline text-to-speech app. Select text in any app, press a shortcut, and hear it read aloud.**

AI voice inference, running on your computer.

![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)
![License](https://img.shields.io/badge/license-MIT-blue)
![GitHub Downloads (all assets, all releases)](https://img.shields.io/github/downloads/rishiskhare/parrot/total)

[Download](https://parrot.rishiskhare.com/) · [Hear the voice](https://drive.google.com/file/d/10nEemc1hR_0yckWwOrvKcle3hOjsCx5n/view?usp=sharing)

</div>

## How it works

1. Select text in any app.
2. Press `Option+Space` on macOS or `Ctrl+Space` on Windows and Linux.
3. Parrot reads it aloud. Press the shortcut again to stop.

To change the shortcut, go to **Settings → General**. There you can also turn on a pause/resume shortcut: `Option+P` on macOS, `Alt+P` on Windows and Linux.

Parrot uses [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M), a ~200 MB open-weight model. On the **Models** page, you can also download:

- [Phonon-31M](https://huggingface.co/gradium/phonon-31m-en), a ~70 MB English-only model.
- [Pokka Mini](https://huggingface.co/bgub/pokka), a ~170 MB model that speaks 15 languages.
- [Pokka](https://huggingface.co/bgub/pokka), a ~490 MB model that speaks 25 languages but works more slowly.

## Install

Download Parrot from the [Parrot website](https://parrot.rishiskhare.com/). On first launch, it downloads the speech model once. After that, it works offline.

### macOS

Requires macOS 13.4 or later on Apple Silicon. Parrot asks for Accessibility permission, which it needs to copy the text you select.

### Windows

The installer isn't code-signed yet, so Windows may stop it from running:

- **"Windows protected your PC":** click **More info**, then **Run anyway**.
- **Smart App Control is on** (Windows Security → App & browser control): Windows blocks the installer with no way to run it. Parrot can't be installed on that PC until the installer is signed.

### Linux

Requires glibc 2.39 or later (for example, Ubuntu 24.04 or Fedora 40 and later).

On Wayland, bind a key in your desktop environment's settings to run this command. It starts or stops speaking.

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

- The speaking overlay is off by default on Linux, because some compositors make it the active window and it takes focus from your app. To turn it on, go to **Settings → Advanced → Show Overlay**. On Wayland, you may not be able to drag it.
- If you see `error while loading shared libraries: libgtk-layer-shell.so.0`, install `libgtk-layer-shell0` (Ubuntu/Debian) or `gtk-layer-shell` (Fedora, Arch).

</details>

## Languages and voices

With Kokoro, Parrot speaks English (US and UK), Spanish, French, Hindi, Italian, Japanese, Brazilian Portuguese, and Mandarin Chinese, with 53 voices. Phonon speaks English with four voices: Harper and Easton (US), and Pippa and Hugh (UK). Parrot picks a voice that matches your system language. To choose a different language or voice, go to **Settings → General**.

Pokka Mini speaks Arabic, Czech, English (US, UK, and Australia), French, German, Hindi, Italian, Japanese, Korean, Mandarin Chinese, Persian, Portuguese, Russian, Spanish, and Ukrainian, with 30 voices. Pokka adds Bengali, Cantonese, Dutch, Indonesian, Polish, Swedish, Thai, Turkish, Urdu, and Vietnamese, with one voice each.

With a Pokka model, you can also make a voice from a recording of yours. Go to **Settings → General**, click **Create a voice**, and read a few sentences aloud. The recording and the voice stay on your computer, and both Pokka models can use the voice. Create a voice of another person only with their permission.

<details>
<summary>All Kokoro voices</summary>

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
| Chinese (Mandarin)     | Xiaobei, Xiaoxiao, Xiaoyi                                                  | Yunjian, Yunxi, Yunxia, Yunyang                            |

</details>

## FAQ

**Doesn't my Mac already do this?**

Sort of. macOS has Speak Selection (`Option+Esc`), but its voices sound robotic, especially over long passages. Parrot uses Kokoro, a neural voice model that sounds natural enough to listen to for an hour. It also works on Windows and Linux.

## Contributing

Bug reports and pull requests are welcome. For a new feature, [open an issue](https://github.com/rishiskhare/parrot/issues) first. Before you send a pull request, run the checks in [AGENTS.md](AGENTS.md). Contributions are licensed under the [MIT License](LICENSE).

### Build from source

1. Install [Rust](https://rustup.rs/) with rustup, [Bun](https://bun.sh/), and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.
2. On Linux, also install the packages below.
3. Run `bun install`, then `bun run tauri dev`.

<details>
<summary>Linux packages</summary>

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

</details>

## Credits and license

Parrot is a fork of [Handy](https://github.com/cjpais/Handy) by [CJ Pais](https://github.com/cjpais) (© 2025 CJ Pais). Speech synthesis uses [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) and [Phonon-31M](https://huggingface.co/gradium/phonon-31m-en) by [Gradium](https://huggingface.co/gradium), whose model and voices are released under the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0). It also uses [Pokka](https://github.com/bgub/pokka), which has the same license. Pokka includes [Mimi](https://huggingface.co/kyutai/mimi) by Kyutai, released under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Its [voice list](https://huggingface.co/bgub/pokka/blob/1d01f1defb43f71f35869675f0dd00be3a366ed1/pokka-q8/voices/ATTRIBUTION.md) credits the recordings behind each voice. Parrot and Handy are both released under the [MIT License](LICENSE).
