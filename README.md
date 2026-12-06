<p align="center">
  <img src="assets/icons/resona.svg" alt="Resona" width="96" height="96" />
</p>

# Resona

**Resona** is a pure-Rust native YouTube Music desktop studio (`eframe`/`egui` + `symphonia` + `reqwest`/`rustls`) built for **Windows 10/11** and **Linux / Fedora**. Designed for instant startup, low RAM footprint, and **0.00% idle/minimized CPU overhead while gaming (e.g., CS2)** — with zero Electron, Chromium, WebView2, or C media library bloat.

---

## Install as an App

### Windows 10/11 (One-Line App Install — Recommended)

Open PowerShell and run:

```powershell
irm https://github.com/Grinnazar/yt-music-fast/releases/latest/download/install-windows.ps1 | iex
```

What it does:
- Downloads `resona-windows-x86_64.exe` and strictly verifies its SHA-256 hash against `SHA256SUMS.txt`.
- Installs Resona into `%LOCALAPPDATA%\Resona\resona.exe` (100% standalone, zero external DLLs).
- Creates **Start Menu** and **Desktop** shortcuts with the embedded Resona icon.
- Registers Resona in **Windows Installed Apps** (*Add or Remove Programs*) with clean uninstall support, and launches Resona immediately.

### Linux / Fedora (One-Line App Install — Recommended for 1-Click In-App Updates)

```bash
curl -fsSL https://github.com/Grinnazar/yt-music-fast/releases/latest/download/install-linux.sh | bash
```

What it does:
- Downloads `resona-linux-x86_64`, strictly verifies its SHA-256 hash against `SHA256SUMS.txt`, and installs to `~/.local/bin/resona` (no `sudo` required).
- Registers the Resona SVG/PNG icons and `~/.local/share/applications/resona.desktop` so Resona appears in your desktop Applications menu with its native icon and Wayland `StartupWMClass=resona`.
- Because it lives in your user directory, Resona can perform **instant 1-click self-updates** directly inside the app.

### Fedora Native `.rpm` Package

Download `resona-0.3.1-1.x86_64.rpm` from [GitHub Releases](https://github.com/Grinnazar/yt-music-fast/releases/latest) and install with DNF:

```bash
sudo dnf install ./resona-0.3.1-1.x86_64.rpm
```

Installs `/usr/bin/resona`, `/usr/share/applications/resona.desktop`, and `hicolor` SVG/PNG icons system-wide.

### Updating & Uninstalling

- **1-Click In-App Updates:** Resona quietly checks GitHub Releases on startup and whenever you click the **Update** button in the bottom-left sidebar. When a new version is available, click the highlighted **`Update vX.Y.Z`** pill to stream-download with live progress, verify the SHA-256 checksum, atomically replace the binary, and relaunch automatically. (If installed system-wide via `.rpm`, Resona detects the read-only system directory and points you to the release page / package manager.)
- **Portable Binary -> App Registration:** If you launch a standalone downloaded binary directly, Resona displays a subtle **Install App** button in the sidebar (or run `resona --install`) to register it into your OS app launcher.
- **Uninstalling:** Run `resona --uninstall` on Linux or Windows (or remove **Resona** from Windows **Settings → Apps → Installed apps**).

---

## Highlights & Architecture

- **Zero Browser Engine Overhead**: Native GPU-accelerated `eframe`/`egui` UI instead of Electron/Chromium (~120 MiB PSS live on Fedora 45 vs. 300–600 MiB for Electron clients, and **0.00% settled idle/minimized CPU**).
- **Dynamic Album-Art Colors + 10 Theme Styles**:
  - 36-bin HSL album-art extraction adapts canvas, surfaces, ambient glows, buttons, and scrub/karaoke accents to the playing cover — including true **Pitch Black** monochrome palettes for black/dark covers and **Graphite Platinum** for light/silver covers, all WCAG-contrast checked.
  - Built-in **Style** picker in the sidebar with **10 persisted Theme Styles**: `Auto (Album Art)`, `Pitch Black (AMOLED)`, `Graphite Mono`, `Obsidian Crimson`, `Midnight Blue`, `Emerald Night`, `Warm Amber`, `Violet Synth`, `Rose Quartz`, and `Teal Wave` (saved to `settings.json`).
  - Smooth 400 ms ease-out transitions that halt repaints completely once settled or minimized.
- **Obsidian Studio Settings Menu (`Ctrl+,`)**:
  - Dedicated Settings view with 6 organized cards: **Appearance** (10 theme preset swatches, optional **UI Scale** setting from `85%` to `150%` with presets & `Ctrl++`/`Ctrl+-`/`Ctrl+0` zoom shortcuts, and animations toggle), **Window & System** (minimize-to-tray, cross-platform launch at login, startup update checks, OS desktop integration), **Playback & Audio** (`Auto` / `High` / `Normal` stream quality selector, autoplay similar tracks, remembered volume & mute, live audio backend status), **Account & Storage** (Google session status, artwork cache VRAM stats & clear button, config folder shortcut), **Keyboard Shortcuts**, and **About Resona**.
  - All preferences persist cleanly to `settings.json` with automatic backward compatibility.
- **Cross-Platform System Tray, Single-Instance Wakeup & Background Playback**:
  - Pure-Rust D-Bus `StatusNotifierItem` (`ksni`) on Linux and native Win32 notification area (`tray-icon`) on Windows — zero GTK or C system library requirements.
  - Closing the window optionally minimizes Resona to the system tray / Windows hidden icons while music, radio continuation, and OS media controls continue uninterrupted with **0.00% hidden UI CPU**.
  - Left-click / activate restores and focuses Resona immediately; right-click provides live track status, Show/Hide, Play/Pause, Next, Previous, and Quit Resona (or press `Ctrl+Q` anytime for a full exit).
  - **Single-Instance Lock & Foreground Activation**: Launching Resona again from your desktop launcher, shortcut, or terminal wakes and focuses the already-running window/tray instance via local IPC (Unix domain socket on Linux; Windows named pipe + mutex on Windows) instead of spawning duplicate processes.
- **Focused Playing & QoL Micro-Animations**:
  - Live 3-bar organic playing equalizer on active track rows, cards, queue items, and player bar, smooth sub-millisecond scrub-bar interpolation, subtle artwork & karaoke breathing accents, smooth album-art fade-ins, tactile hover/press feedback, like pulse, and crisp view/toast transitions.
  - **Strictly focus-gated**: continuous playback repaints run only while playing, focused, visible, and enabled — pausing immediately to zero continuous repaints whenever unfocused, minimized/hidden in tray, paused, or disabled in Settings.
- **Clickable Artist Pages**:
  - Click any artist link (Player Bar, Karaoke stage, Discover, Search, Liked Songs, Playlists/Albums, Queue) to open full YouTube Music Artist pages with hero banners, subscriber counts, expandable bio, **Top Songs** (*See all songs*), **Albums**, **Singles & EPs**, and **Fans Might Also Like**.
- **Interactive UI Polish**:
  - Unclipped foreground scrub-bar thumb with floating timestamp preview pill, per-card album-color hover glows, right-click track context menus (`Play now`, `Play next`, `Add to queue`, `Go to artist`), and Back/Forward history (`Alt+Left` / `Alt+Right`, mouse side buttons).
- **Bounded 8 MiB Sliding-Window Audio Engine & Instant Playback**:
  - Direct MP4/AAC stream resolution via YouTube InnerTube (`VISIONOS` primary with mid-file Range verification and `IOS`/`ANDROID_VR` fallback), a persistent warm `boa_engine` JS cipher worker + disk cache, proactive startup warming & next-track stream prefetching, and pure-Rust `symphonia` decoding.
  - Streams audio with progressive chunk-0 playback start in 256 KiB HTTP `Range` chunks inside a strictly bounded **32-slot (8 MiB max) LRU cache** with a pinned 64 KiB header prefix for instant seeking and automatic HTTP 403/410 URL refresh.
  - Native audio output with warm device reuse across track switches: runtime `dlopen` of `libpulse-simple.so.0` (PipeWire / PulseAudio, ALSA fallback) on Linux; native `cpal` WASAPI with automatic resampling on Windows.
- **Live Karaoke Synchronized Lyrics**:
  - Dual-source zero-API-key pipeline: YouTube Music timed lyrics (`ANDROID_MUSIC`) with automatic fallback to [LRCLIB](https://lrclib.net) synced LRC lyrics and plain-text fallback.
  - Full-stage Karaoke view and side panel with smooth intra-line progress fill, auto-centering scroll, click-to-seek, and `±0.25s` timing offset controls.
- **Native OS Media Controls**: Pure-Rust MPRIS (`zbus`) on Linux and native Windows SMTC (`HWND`) on Windows 10/11 for hardware media keys and OS now-playing overlays.
- **Modular 4-Crate Workspace**:
  - `crates/ytm-core`: Shared domain models, errors, and `StreamResolver` trait.
  - `crates/ytm-api`: InnerTube API client, one-click isolated-browser Google sign-in + manual Cookie/cURL fallback + `SAPISIDHASH`, stream resolver, and dual-source lyrics.
  - `crates/audio-engine`: Bounded 8 MiB HTTP source, `symphonia` decoder, lock-free `rtrb` audio ring buffer, Linux/Windows audio output, and OS media controls.
  - `crates/ui-app`: Native desktop GUI, dynamic theming, bounded 64-slot thumbnail texture cache, pure-Rust SHA-256 GitHub updater, and native OS app registration.

---

## One-Click Google Sign-In & Privacy

Guest mode works immediately out of the box for **Discover / Explore**, **Search**, **Artist Pages**, **Radio Queue**, **Playback**, and **Live Karaoke Lyrics**.

To access **Liked Songs**, **Library Playlists**, and **Like / Dislike** ratings, click **Sign in with Google** in the sidebar:

1. **One-Click Browser Sign-In (Recommended):** Click **Continue in Chrome / Edge / Firefox** — Resona opens a clean, isolated temporary login window (supporting native & Flatpak Chrome/Edge/Brave/Chromium and Firefox on Linux and Windows). Sign in to your Google account as normal, and the window automatically closes, wipes its temporary profile, and connects your library.
2. **Manual Paste Fallback (Advanced):** Expand **Advanced: Paste Cookie / cURL manually** in the sign-in modal if you prefer pasting a DevTools `Copy as cURL`, `Copy as fetch`, or `Cookie` header.

**Zero spyware / zero browser snooping guarantee:**
- Resona **never** accesses your personal browser profiles, saved passwords, browsing history, DPAPI blobs, or OS keyrings — one-click sign-in strictly uses a brand-new temporary directory created for that login and deleted immediately afterward.
- Your session is verified against `music.youtube.com/youtubei/v1/account/account_menu` and stored locally at your OS config directory (`session.json`, restricted to `0o700` dir / `0o600` file permissions on Unix; automatically migrates existing legacy `yt-music-fast` sessions).
- Network traffic is strictly limited to `music.youtube.com`, `www.youtube.com`, `googlevideo.com`, `lrclib.net`, YouTube thumbnail hosts, and `api.github.com` / `github.com` for release checks and updates (plus loopback `127.0.0.1` CDP only while a Chromium login popup is open).
- Click **Sign Out** in the sidebar at any time to immediately clear memory and delete `session.json` from disk.

---

## Building & Auditing from Source

### Linux (native)

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
# Output: target/release/resona
```

### Windows 10/11 (native MSVC)

With standard Rust (`x86_64-pc-windows-msvc` toolchain):

```powershell
cargo test --workspace
cargo build --release
# Output: target\release\resona.exe
```

### Cross-Compiling Windows Binary from Fedora Linux (`x86_64-pc-windows-gnullvm`)

Requires the `x86_64-pc-windows-gnullvm` Rust target and `llvm-mingw` in `PATH`:

```bash
rustup target add x86_64-pc-windows-gnullvm
cargo build --release --target x86_64-pc-windows-gnullvm
# Output: target/x86_64-pc-windows-gnullvm/release/resona.exe (with embedded resona.ico & VERSIONINFO)
```

### Live API Smoke Test (Optional)

```bash
cargo test -p ytm-api -- --ignored --nocapture
```

---

## Keyboard Shortcuts

Active whenever no text field is focused:

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Left` / `Right` | Seek backward / forward 5 seconds |
| `Ctrl+Left` / `Ctrl+Right` | Previous / Next track |
| `Up` / `Down` | Volume up / down 5% |
| `M` | Mute / Unmute |
| `L` | Toggle Live Karaoke Lyrics view |
| `Q` | Toggle Up Next Queue drawer |
| `Alt+Left` / `Alt+Right` | Navigate Back / Forward through page history |
| `Ctrl+F` | Focus Search bar (works from anywhere) |
| `Ctrl+,` | Open Settings (works from anywhere) |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom UI scale up / down / reset to 100% (works from anywhere) |
| `Ctrl+Q` | Quit Resona completely (bypasses close-to-tray) |

## CLI Options

```text
resona [OPTIONS]

OPTIONS:
    --install                                                                       Register Resona as a native desktop app
    --uninstall                                                                     Remove desktop registration, shortcuts, and installed binary
    --screenshot <path>                                                             Render, save PNG screenshot, and exit
    --demo-view <home|liked|playlists|karaoke|artist|search|auth|style|settings>    Seed deterministic demo data for UI preview
    --demo-cover <indigo|emerald|amber|crimson|magenta|cyan|violet|black|silver|teal>
                                                                                    Select demo cover art palette
    --demo-scrub-hover                                                              Show hovered scrub knob & timestamp pill in demo mode
    --demo-scale <0.85..1.50>                                                       Override UI scale factor for screenshots & previews
    -V, --version                                                                   Print version information
    -h, --help                                                                      Print help message
```
