# YT Music Fast

An ultra-lightweight, native desktop YouTube Music client written in **pure Rust** (`eframe`/`egui` + `symphonia` + `reqwest`/`rustls`). Built for instant startup, low RAM footprint, and **~0% idle/minimized overhead while gaming (e.g., CS2)** — with zero Chromium, Electron, WebView2, or C media library bloat.

## Highlights & Architecture

- **Zero Browser Engine Overhead**: Native GPU-accelerated `eframe`/`egui` UI instead of Electron/Chromium (measured **94.8 MiB PSS / 72.4 MiB private heap** live on Fedora 45 vs. 300–600 MiB for Electron clients, and **0.00% settled idle CPU**).
- **Gaming-Friendly Repaint & Audio Policy**:
  - Minimizing the window halts scheduled UI repaints and suppresses background UI wakeups completely.
  - Pausing or stopping playback flushes/pauses the OS audio stream and parks playback threads at **~0% CPU**.
- **Bounded 8 MiB Sliding-Window Audio Engine**:
  - Direct MP4/AAC stream resolution via YouTube InnerTube (`VISIONOS` primary with mid-file Range verification and `IOS`/`ANDROID_VR` fallback) and pure-Rust `symphonia` decoding.
  - Streams audio in 256 KiB HTTP `Range` chunks inside a strictly bounded **32-slot (8 MiB max) LRU cache** with a pinned 64 KiB header prefix for instant seeking and automatic HTTP 403/410 URL refresh.
  - Native audio output: runtime `dlopen` of `libpulse-simple.so.0` (PipeWire / PulseAudio, ALSA fallback) on Linux; native `cpal` WASAPI with automatic sample-rate resampling on Windows.
- **Live Karaoke Synchronized Lyrics**:
  - Dual-source zero-API-key pipeline: YouTube Music timed lyrics (`ANDROID_MUSIC`) with automatic fallback to [LRCLIB](https://lrclib.net) synced LRC lyrics and plain-text fallback.
  - Full-stage Karaoke view and side panel with smooth intra-line progress fill, auto-centering scroll, click-to-seek, and `±0.25s` timing offset controls.
- **Native OS Media Controls**: Pure-Rust MPRIS (`zbus`) on Linux and native Windows SMTC (`HWND`) on Windows 10/11 for hardware media keys and OS now-playing overlays.
- **Modular 4-Crate Workspace**:
  - `crates/ytm-core`: Shared domain models, errors, and `StreamResolver` trait.
  - `crates/ytm-api`: InnerTube API client, transparent browser-paste auth + `SAPISIDHASH`, stream resolver, and dual-source lyrics.
  - `crates/audio-engine`: Bounded 8 MiB HTTP source, `symphonia` decoder, lock-free `rtrb` audio ring buffer, Linux/Windows audio output, and OS media controls.
  - `crates/ui-app`: Native desktop GUI, bounded 64-slot thumbnail texture cache, and CLI hooks.

---

## Ready-to-Run Binaries

Pre-built release binaries from this workspace:

| Platform | Path | Size | Notes |
| --- | --- | --- | --- |
| **Linux (Fedora x86_64)** | `target/release/yt-music-fast` | ~16.8 MiB | Wayland/X11 + PipeWire/PulseAudio (`dlopen`) |
| **Windows 10/11 (x86_64)** | `target/x86_64-pc-windows-gnullvm/release/yt-music-fast.exe` | ~11.4 MiB | **100% standalone** — zero external MinGW/runtime DLLs; copy anywhere and run |

```bash
# Run on Linux
./target/release/yt-music-fast
```

On Windows 10/11, copy `yt-music-fast.exe` to any folder and double-click it (uses built-in Windows/UCRT DLLs only, with native WASAPI audio and Windows SMTC).

---

## Building & Auditing from Source

### Linux (native)

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
```

### Windows 10/11 (native MSVC)

With standard Rust (`x86_64-pc-windows-msvc` toolchain):

```powershell
cargo test --workspace
cargo build --release
# Output: target\release\yt-music-fast.exe
```

### Cross-Compiling Windows Binary from Fedora Linux (`x86_64-pc-windows-gnullvm`)

Requires the `x86_64-pc-windows-gnullvm` Rust target and `llvm-mingw` in `PATH`:

```bash
rustup target add x86_64-pc-windows-gnullvm
cargo build --release --target x86_64-pc-windows-gnullvm
# Output: target/x86_64-pc-windows-gnullvm/release/yt-music-fast.exe
```

### Live API Smoke Test (Optional)

```bash
cargo test -p ytm-api -- --ignored --nocapture
```

---

## Transparent Google Sign-In & Privacy

Guest mode works immediately out of the box for **Discover / Explore**, **Search**, **Radio Queue**, **Playback**, and **Live Karaoke Lyrics**.

To access **Liked Songs**, **Library Playlists**, and **Like / Dislike** ratings, sign in via the in-app **Sign In** modal:

1. Open [https://music.youtube.com](https://music.youtube.com) in your browser while signed in.
2. Press **F12** → **Network** → filter by `youtubei` → click any `browse` or `next` request.
3. Right-click → **Copy as cURL** (bash or cmd), **Copy as fetch**, or copy the `Cookie` header, then paste into the app and click **Connect Account**.

**Zero spyware / zero browser snooping guarantee:**
- The app **never** reads browser profile directories, SQLite cookie databases, DPAPI blobs, or OS keyrings.
- Your pasted session is verified against `music.youtube.com/youtubei/v1/account/account_menu` and stored locally at your OS config directory (`session.json`, restricted to `0o700` dir / `0o600` file permissions on Unix; `%APPDATA%\ytmusicfast\yt-music-fast\config\session.json` on Windows).
- Network traffic is strictly limited to `music.youtube.com`, `www.youtube.com`, `googlevideo.com`, `lrclib.net`, and YouTube thumbnail hosts.
- Click **Sign Out** in the sidebar at any time to immediately clear memory and delete `session.json` from disk.

---

## Keyboard Shortcuts

Active whenever no text field is focused:

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Left` / `Right` | Seek backward / forward 5 seconds |
| `Up` / `Down` | Volume up / down 5% |
| `L` | Toggle Live Karaoke Lyrics view |
| `Q` | Toggle Up Next Queue drawer |
| `Ctrl+F` | Focus Search bar (works from anywhere) |

## CLI Options

```text
yt-music-fast [OPTIONS]

OPTIONS:
    --screenshot <path>                             Render, save PNG screenshot, and exit
    --demo-view <home|liked|playlists|karaoke|auth> Seed deterministic demo data for UI preview
    -h, --help                                      Print help message
```
