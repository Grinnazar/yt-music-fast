%global debug_package %{nil}

Name:           resona
Version:        0.3.1
Release:        1%{?dist}
Summary:        Native YouTube Music Studio
License:        MIT
URL:            https://github.com/Grinnazar/yt-music-fast
ExclusiveArch:  x86_64

Source0:        resona-linux-x86_64
Source1:        resona.desktop
Source2:        resona.svg
Source3:        resona-256.png
Source4:        resona-64.png

Requires:       hicolor-icon-theme

%description
Resona is an ultra-low-overhead, pure-Rust native YouTube Music desktop client
with dynamic album theming, karaoke-synced lyrics, and native MPRIS media
controls — zero Electron, Chromium, or WebView overhead.

%prep
# Prebuilt release binary and assets are supplied directly via _sourcedir.

%build
# No-op: binary is built ahead of time with Cargo release profile.

%install
install -Dm0755 %{SOURCE0} %{buildroot}%{_bindir}/resona
install -Dm0644 %{SOURCE1} %{buildroot}%{_datadir}/applications/resona.desktop
install -Dm0644 %{SOURCE2} %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/resona.svg
install -Dm0644 %{SOURCE3} %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/resona.png
install -Dm0644 %{SOURCE4} %{buildroot}%{_datadir}/icons/hicolor/64x64/apps/resona.png

%files
%{_bindir}/resona
%{_datadir}/applications/resona.desktop
%{_datadir}/icons/hicolor/scalable/apps/resona.svg
%{_datadir}/icons/hicolor/256x256/apps/resona.png
%{_datadir}/icons/hicolor/64x64/apps/resona.png

%changelog
* Sun Dec 06 2026 Grinnazar <grinnazar@users.noreply.github.com> - 0.3.1-1
- Add cross-platform single-instance lock & foreground activation IPC so relaunching Resona wakes and focuses the running tray/window instance cleanly
- Cut first-song cold delay and track-switch playback latency (~55x faster) via base.js cipher slicer fix, persistent warm boa_engine JS worker + disk cache, proactive startup/next-track prefetching, progressive chunk-0 streaming, and warm audio output reuse
- Add optional UI Scale setting (85%-150%, presets 90%-150%, Ctrl++ / Ctrl+- / Ctrl+0 shortcuts) with high-scale layout polish

* Fri Dec 04 2026 Grinnazar <grinnazar@users.noreply.github.com> - 0.3.0-1
- Add Obsidian Studio Settings menu (Ctrl+,) with theme presets, audio quality selector, launch-at-login, autoplay radio, remembered volume, cache tools, and desktop integration controls
- Add cross-platform system tray & minimize-to-tray background playback (Linux StatusNotifierItem via ksni; Windows native tray-icon) with live media menu and Ctrl+Q explicit exit
- Add focus-gated playing equalizer and tasteful QoL micro-animations that pause to zero continuous repaints when unfocused, hidden, paused, or disabled

* Thu Dec 03 2026 Grinnazar <grinnazar@users.noreply.github.com> - 0.2.1-1
- Fix LOGIN_REQUIRED playback failures by resolving authenticated WEB_REMIX/TVHTML5/WEB_CREATOR streams with pure-Rust base.js cipher execution
- Wrap long error toasts cleanly and invalidate stream caches on sign-in/sign-out

* Wed Dec 02 2026 Grinnazar <grinnazar@users.noreply.github.com> - 0.2.0-1
- Rebrand to Resona v0.2.0 with native desktop integration, dynamic album theming, and in-app updater
