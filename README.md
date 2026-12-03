# SP-404MKII Streamer & Sample Crate

A lightweight Linux terminal audio bridge and sample workstation for the Roland SP-404MKII. Enables native 48 kHz stereo streaming directly into Discord, Vesktop, and OBS via application screen share, paired with an integrated sample conforming deck, SD card manager, and `128 × 64` OLED studio.

![SP-404MKII Streamer Preview](assets/sp404-streamer.png)

---

## Overview

On Linux, Discord and Vesktop capture audio exclusively from application windows during screen shares, ignoring USB hardware inputs. Routing sampler outputs into a microphone channel forces the audio through aggressive noise suppression, echo cancellation, and mono compression.

**SP-404MKII Streamer** bridges your sampler directly to an application playback stream in native PipeWire without manual patchbay configuration:

- **Zero-Latency Monitoring:** Full 48 kHz stereo audio routed through a virtual application node recognized by Discord screen capture.
- **Native Terminal UI (`ratatui` + `crossterm`):** Uses a transparent terminal-native palette (`Color::Reset`) that inherits your terminal's background and theme with Roland accents, ANSI-256 fallback, and `--no-color` / `NO_COLOR` high-contrast monochrome support.
- **Multi-Shape Responsive Scaling:** Adapts cleanly across terminal sizes and aspect ratios (wide split-pane, tall-narrow stacked, short-wide, and `Tab`-switched compact views) with non-blocking worker threads for all disk I/O, audio decoding, slicing, and export.
- **Privacy-Safe Floating Window (`--window`):** Launches inside a dedicated `112×30` floating terminal (`app-id`/`class = io.github.sp404_streamer`) with automatic XDG `.desktop`/icon registration and PipeWire parent-PID binding (`--bind-parent-pid`) so Discord/Vesktop captures audio straight from the dedicated window without exposing your main terminal tabs.
- **Hardware-Aware Sample Management & OLED Studio:** Batch-audition, auto-chop, normalize, reorder, conform, and sync kits or `128 × 64` 1-bit animated BMP screens directly to your SP-404MKII SD card.

---

## Features

### 1. Stream HUD

- **Adaptive Stereo VU Meters:** Dual peak meters that scale across terminal widths with peak-hold readouts, decibel scale, and latching overload clip indicators.
- **Uniform `j/k` + `h/l` Controls:** Adjust monitor gain (`0` unity reset), cycle output sinks (headphones, studio monitors, USB DACs, or system default), mute local speakers (`m`), and reset clip latches (`c`).
- **Low Latency & Hotplug:** Native PipeWire buffer allocation (~5.3 ms) with automatic audio routing recovery whenever the SP-404MKII is connected or reconnected over USB.

### 2. Sample Crate & SD Sync

- **Built-In `yazi`-Style File Browser:** Terminal-native file & folder browser (no desktop GTK popups) featuring per-directory cursor memory, dotfile toggle (`.`), whole-folder staging (`a`), and automatic dual-pane or `Tab`-switched compact layouts.
- **Instant Auditioning:** `Space`-triggered sample preview routed straight through the PipeWire monitor engine.
- **Braille Waveform & Auto-Chop Slicer:** Overview waveform display with duration, peak dBFS metrics, live playhead tracking, and transient/even-grid slicing (`4/8/12/16` slices, adjustable sensitivity `-`/`+`, and `X` export as `01_..16_` WAVs).
- **Kit Arrangement & Modal Conform Export (`w`):** Live search filtering (`/`), pad reordering (`Ctrl+↑/↓` or `Ctrl+k/j`), and batch conforming to **48,000 Hz 16-bit linear PCM WAV** with optional TPDF dithering, leading silence trimming, de-click micro-fades, mono polyphony preservation (1 voice instead of 2), and FAT32/OLED filename sanitization.
- **SD Hotplug & Safe Ejection:** Discovers SD cards via `udisks2`, checks hardware write-lock switches and free space, and supports mount (`M`), browse (`B`), rescan (`R`), and safe flush + unmount (`E`).

### 3. OLED Screen Studio (`128 × 64` 1-Bit BMP)

- **Braille `128 × 64` Simulator:** Aspect-preserving `4:1` dot-matrix OLED preview with an embedded bottom playback scrubber (`▶`/`⏸`, frame counter, FPS) and Amber/White tint toggle.
- **Image Ingestion & Procedural Presets:** Browse `.gif`, `.png`, `.jpg`, `.webp`, and `.bmp` files directly in the TUI picker (`o`), paste from the Linux clipboard (`p` via `arboard`), or test immediately with built-in _Cassette Tape Reels_, _Harmonic Oscilloscope_, and _SP-404 Beat Spectrum_ presets.
- **Uniform `j/k` + `h/l` Dithering Controls:** Real-time Floyd-Steinberg, Bayer 4×4, and Hard Threshold dithering with adjustable threshold, contrast, invert, FPS, and project slot (`PROJECT_01..16`).
- **One-Key SD Project Sync (`w`):** Writes 1,086-byte Windows v3 `BITMAPINFOHEADER` 1-bit monochrome BMPs (`startup_1..2.bmp` and `screen_saver_1..16.bmp`) into `EXPORT/PROJECT/PROJECT_XX/PICTURE/`, accompanied by an inline hardware import checklist modal (`g`).

---

## Controls & Shortcuts

### Global

| Key                     | Action                                                                        |
| :---------------------- | :---------------------------------------------------------------------------- |
| **`1` / `2` / `3`**     | Switch to **Stream HUD**, **Sample Crate**, or **OLED Studio**                |
| **`Tab` / `Shift+Tab`** | Switch focus between Browser and Staged Crate panes (in Crate) or cycle tabs  |
| **`M`**                 | Mount detected unmounted SD card                                              |
| **`E`**                 | Safely flush caches and eject mounted SD card                                 |
| **`B`**                 | Jump browser to / pick the mounted SD card folder                             |
| **`R`**                 | Rescan connected SD cards                                                     |
| **`F2`**                | Toggle terminal mouse capture (temporarily disable for native text selection) |
| **`L`**                 | Toggle Event Log modal                                                        |
| **`?`**                 | Toggle Help & Keybindings modal                                               |
| **`q` / `Ctrl+C`**      | Quit cleanly (or `Esc` to close an active modal / cancel an active export)    |

### 1. Stream HUD

| Key                       | Action                                                               |
| :------------------------ | :------------------------------------------------------------------- |
| **`j` / `k`** (`↓` / `↑`) | Move between Gain, Output Sink, Local Speakers, and Reset Clips rows |
| **`h` / `l`** (`←` / `→`) | Adjust monitor gain or cycle output sink                             |
| **`Space` / `Enter`**     | Toggle or activate the selected row                                  |
| **`0`**                   | Reset monitor gain to unity (`100% / 0 dB`)                          |
| **`m`**                   | Mute / unmute local speaker monitor                                  |
| **`s`**                   | Cycle PipeWire output sink                                           |
| **`r`**                   | Refresh available PipeWire output sinks                              |
| **`c`**                   | Reset latched clip indicators                                        |

### 2. Sample Crate

#### Files Browser Pane

| Key                         | Action                                                      |
| :-------------------------- | :---------------------------------------------------------- |
| **`j` / `k`** (`↓` / `↑`)   | Move cursor                                                 |
| **`h` / `←` / `Backspace`** | Go to parent directory (remembers previous cursor position) |
| **`l` / `→` / `Enter`**     | Open directory or stage selected audio file                 |
| **`Space`**                 | Preview / stop audio file under cursor                      |
| **`a`**                     | Stage all supported audio files in the selected directory   |
| **`.`**                     | Toggle hidden dotfiles                                      |
| **`w`**                     | Open **Conform & Export** modal                             |

#### Staged Crate Pane

| Key                                  | Action                                                                                                      |
| :----------------------------------- | :---------------------------------------------------------------------------------------------------------- |
| **`j` / `k`** (`↓` / `↑`)            | Select staged sample                                                                                        |
| **`Ctrl+k` / `Ctrl+j`** (`Ctrl+↑/↓`) | Reorder pad position (`01–16`)                                                                              |
| **`Space`**                          | Play / stop staged sample audition                                                                          |
| **`Del` / `Backspace` / `x`**        | Remove selected sample from crate                                                                           |
| **`C`**                              | Clear entire crate (with confirmation modal)                                                                |
| **`/`**                              | Edit live search filter (`Esc` clears)                                                                      |
| **`h`**                              | Toggle Auto-Chop slicer                                                                                     |
| **`[` / `]`**                        | Decrease / increase slice count (`4 / 8 / 12 / 16`)                                                         |
| **`g`**                              | Toggle Auto-Chop mode (**Transient** / **Even Grid**)                                                       |
| **`-` / `+`**                        | Adjust transient detection sensitivity                                                                      |
| **`X`**                              | Export chops as sequential `01_..16_` WAVs                                                                  |
| **`w`**                              | Open **Conform & Export** modal (`j/k` field, `h/l`/`Space`/`Enter` edit/toggle, `e` export, `B` browse SD) |

### 3. OLED Studio

| Key                       | Action                                                           |
| :------------------------ | :--------------------------------------------------------------- |
| **`j` / `k`** (`↓` / `↑`) | Select parameter or action row                                   |
| **`h` / `l`** (`←` / `→`) | Adjust parameter value, cycle preset/dither/slot, or step frames |
| **`Enter`**               | Activate selected action row                                     |
| **`Space`**               | Play / pause animation preview                                   |
| **`o`**                   | Open TUI image/GIF browser                                       |
| **`p`**                   | Paste image from Linux clipboard                                 |
| **`0`**                   | Reset brightness/threshold/contrast/invert adjustments           |
| **`w`**                   | Sync 1-bit BMPs to SD card (`PROJECT_XX/PICTURE/`)               |
| **`g`**                   | Toggle SP-404MKII hardware import steps modal                    |

---

## Supported Audio Formats

Decoded natively using pure-Rust decoders (Symphonia) without external library dependencies:

- **WAV** (Linear PCM 16/24/32-bit, IEEE Float)
- **AIFF** / **AIFC**
- **FLAC** (Lossless)
- **MP3** (MPEG-1/2 Audio Layer III)
- **OGG Vorbis**
- **OPUS**

---

## SP-404MKII Conforming Specifications

Exported samples are conformed to Roland SP-404MKII hardware and workflow conventions:

- **48,000 Hz Linear PCM:** Matches the SP-404MKII's native internal sample rate, eliminating hardware resampling overhead during import.
- **Polyphony Preservation:** Preserves mono sources as single-channel mono files, reducing voice consumption against the hardware's 32-voice limit (1 voice for mono vs. 2 voices for stereo).
- **FAT32 Sanitization & OLED Sizing:** Strips FAT32-illegal characters and optionally shortens names for clean, readable display on the 128×64 OLED screen without long marquee scrolls.
- **Kit Ordering (01*–16*):** Optional sequential numbering ensures predictable pad assignment (Pads 1–16) during batch import and in the official Roland SP-404MKII desktop app.
- **Mastering Headroom:** Optional true-peak normalization to a user-defined ceiling (default: `-0.5 dBFS`) to ensure consistent kit volume and prevent inter-sample clipping.

---

## Setup & Usage

### 1. Hardware Configuration (One-Time)

Configure the SP-404MKII for class-compliant USB audio on Linux:

1. Press **[SHIFT] + [PAD 13] (UTILITY)**.
2. Navigate to **SYSTEM** and verify:
   - **USB Driver:** Set to **`GENERIC`** (not `VENDOR`).
   - **USB IN:** Set to **`MIX OUT`** to route pads, effects, and patterns over USB.

### 2. Streaming to Discord or Vesktop (Privacy-Safe Floating Window)

1. Connect the SP-404MKII to your PC via USB-C.
2. Launch `sp404-streamer --window` (or open **SP-404MKII Streamer** from your app launcher / `.desktop` entry).
   - This spawns a dedicated `112×30` floating terminal (`ghostty`, `kitty`, `foot`, `alacritty`, `wezterm`, `$TERMINAL`, etc.) tagged `io.github.sp404_streamer`, auto-installs the XDG `.desktop` launcher/icons into `~/.local/share` on first run, and starts PipeWire with `--bind-parent-pid` bound to that terminal window.
3. In Discord or Vesktop, join a voice channel and click **Share Screen**.
4. Select only the dedicated **SP-404MKII Streamer** window and ensure **"Also share audio"** is checked—keeping your main terminal tabs private.

### 3. CLI Options & Environment

```text
sp404-streamer [OPTIONS]

OPTIONS:
  --window            Launch inside a dedicated floating terminal window (112x30)
  --bind-parent-pid   Attach PipeWire APP_PROCESS_ID to the parent terminal window
  --no-window         Force inline TUI startup even without a controlling TTY
  --no-color          Disable ANSI colors and render in high-contrast monochrome
  --color             Force TrueColor Roland palette regardless of NO_COLOR
  --install-desktop   Install XDG .desktop entry and icons to ~/.local/share
  --uninstall-desktop Remove XDG .desktop entry and icons from ~/.local/share
  -V, --version       Print version information
  -h, --help          Print this help message
```

- **`NO_COLOR`**: Any non-empty value switches automatically to high-contrast monochrome (unless `--color` is passed).
- **`TERMINAL`**: Preferred terminal emulator binary used by `--window` before falling back through `ghostty`, `kitty`, `foot`, `alacritty`, `wezterm`, `xdg-terminal-exec`, and `x-terminal-emulator`.
- **Logs**: Runtime logs are written off-screen to `$XDG_STATE_HOME/sp404-streamer/sp404-streamer.log` (or `/tmp/sp404-streamer.log`) so terminal output never corrupts the alternate screen.

---

## Installation & Building

### Pre-built Binaries & Installer

Download either the standalone Linux binary (`sp404-streamer-linux-x86_64`) or the full archive (`sp404-streamer-x86_64-linux.tar.gz`, containing the binary, `install.sh`, `.desktop` launcher, AppStream metainfo, and icons) along with `sp404-streamer-checksums.txt` from [Releases](https://github.com/cntrvsy/sp404-streamer/releases):

```bash
# Option 1: Install binary, .desktop entry, and icons cleanly to ~/.local
tar -xzf sp404-streamer-x86_64-linux.tar.gz
cd sp404-streamer-x86_64-linux && ./install.sh

# Option 2: Run the standalone binary and self-register its desktop icon
chmod +x sp404-streamer-linux-x86_64
./sp404-streamer-linux-x86_64 --install-desktop
./sp404-streamer-linux-x86_64 --window
```

### Arch Linux / CachyOS (`PKGBUILD`)

A packaging recipe is provided at [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD) for building and installing system-wide (`/usr/bin`, `/usr/share/applications`, and `/usr/share/icons/hicolor`).

### Building from Source

#### Dependencies

```bash
# Arch Linux / CachyOS / Manjaro
sudo pacman -S pipewire clang pkgconf wayland

# Fedora
sudo dnf install pipewire-devel clang pkgconf-pkg-config wayland-devel

# Ubuntu (24.04+) / Debian (12+)
sudo apt install libpipewire-0.3-dev libspa-0.2-dev libclang-dev pkg-config libwayland-dev
```

#### Build & Run

```bash
# Run in current terminal
cargo run --release

# Launch in a dedicated floating terminal window
cargo run --release -- --window

# Install binary to ~/.cargo/bin and register desktop icon
cargo install --path .
sp404-streamer --install-desktop
```

#### Developer Workflow

This repository includes a preconfigured [`.bacon.toml`](.bacon.toml) for background compilation, clippy lint checks, and testing:

```bash
bacon clippy
bacon test
```

---

## Compositor Window Rules (Wayland)

When launched with `sp404-streamer --window` (or via the included [`.desktop` launcher](assets/io.github.sp404_streamer.desktop)), the dedicated terminal window carries `app-id` / `class` = `io.github.sp404_streamer` and requests an initial grid of `112×30` cells. Configure floating rules in your compositor to keep it as a compact utility overlay:

### Niri (`~/.config/niri/config.kdl`)

```kdl
window-rule {
    match app-id="io.github.sp404_streamer"
    open-floating true
}
```

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
windowrulev2 = float, class:^(io\.github\.sp404_streamer)$
```

### Sway (`~/.config/sway/config`)

```sway
for_window [app_id="io.github.sp404_streamer"] floating enable
```

---

## AI Usage Disclosure (0rwx Framework)

<p align="center">
  <a href="https://0rwx.com/">
    <img src="assets/AI-W-light.svg" width="60" height="60" alt="0rwx AI:W - Assisted / Human Reviewed" />
  </a>
  <br />
  <strong>Level AI:W — Assisted / Human Reviewed</strong>
  <br />
  <em>Standardized AI transparency notation (<a href="https://0rwx.com/">0rwx.com</a>)</em>
</p>

SP-404MKII Streamer is developed following the **[0rwx framework](https://0rwx.com/)** at level **AI:W (Assisted / Human Reviewed)**:

- **AI Pair Programming**: Architectural prototyping, Ratatui TUI layout redesigns, Braille widget rendering, XDG packaging scaffolds, and documentation updates were conducted in pair programming sessions with **Google Antigravity** and **Gemini** models.
- **Human Engineering & Verification**: All PipeWire C FFI audio routing, 48 kHz sample conforming and slicing engines, 128×64 1-bit OLED BMP encoding, hardware testing on the Roland SP-404MKII, and unit test suites (35 Rust tests) are directed, reviewed, and verified by human engineering.

---

## License

Distributed under the [MIT License](LICENSE).

Developed by [frStudios](https://frstudios.co.ke/).
