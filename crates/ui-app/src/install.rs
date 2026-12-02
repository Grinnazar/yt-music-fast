//! Native OS desktop registration (`--install` / `--uninstall` and in-app Install button).

use std::path::Path;

#[cfg(target_os = "linux")]
const RESONA_SVG: &[u8] = include_bytes!("../../../assets/icons/resona.svg");
#[cfg(target_os = "linux")]
const RESONA_PNG_256: &[u8] = include_bytes!("../../../assets/icons/resona-256.png");

/// Returns `true` if the current executable is running from a standard installed app location
/// and (on Linux) has a desktop entry registered.
pub fn is_installed_as_app() -> bool {
    platform::is_installed_as_app()
}

/// Registers Resona as a native desktop application (binary copy, icons, desktop entry / shortcuts,
/// and Windows Uninstall registry entry).
pub fn install_app() -> Result<String, String> {
    platform::install_app()
}

/// Removes Resona's desktop registration, shortcuts/desktop entry, icons, registry key, and installed binary.
pub fn uninstall_app() -> Result<String, String> {
    platform::uninstall_app()
}

#[cfg(any(target_os = "linux", test))]
fn format_desktop_entry(exec_path: &Path) -> String {
    let raw = exec_path.to_string_lossy();
    let exec_field = if raw.contains([' ', '\t', '"', '\\']) {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        raw.into_owned()
    };

    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Resona\n\
         GenericName=Music Player\n\
         Comment=Native YouTube Music Studio\n\
         Exec={exec_field}\n\
         Icon=resona\n\
         StartupWMClass=resona\n\
         Categories=AudioVideo;Audio;Music;Player;\n\
         Keywords=YouTube;Music;Audio;Streaming;Player;Lyrics;\n\
         Terminal=false\n\
         StartupNotify=true\n"
    )
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(any(target_os = "windows", test))]
fn is_path_inside_windows_dir(exe: &Path, dir: &Path) -> bool {
    let exe_norm = normalize_windows_path(exe);
    let dir_norm = normalize_windows_path(dir);
    if dir_norm.is_empty() {
        return false;
    }
    exe_norm == dir_norm
        || exe_norm
            .strip_prefix(&dir_norm)
            .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(target_os = "linux")]
mod platform {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{format_desktop_entry, RESONA_PNG_256, RESONA_SVG};

    fn home_dir() -> Result<PathBuf, String> {
        if let Some(base) = directories::BaseDirs::new() {
            return Ok(base.home_dir().to_path_buf());
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "Could not determine HOME directory.".to_owned())
    }

    fn same_path(a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
    }

    pub(super) fn is_installed_as_app() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let Ok(home) = home_dir() else {
            return false;
        };

        let local_bin = home.join(".local/bin/resona");
        let canonical_exe = fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());

        let in_installed_location = canonical_exe.starts_with("/usr/bin")
            || canonical_exe.starts_with("/usr/local/bin")
            || exe.starts_with("/usr/bin")
            || exe.starts_with("/usr/local/bin")
            || same_path(&exe, &local_bin);

        if !in_installed_location {
            return false;
        }

        let user_desktop = home.join(".local/share/applications/resona.desktop");
        let sys_desktop = Path::new("/usr/share/applications/resona.desktop");
        user_desktop.is_file() || sys_desktop.is_file()
    }

    pub(super) fn install_app() -> Result<String, String> {
        let home = home_dir()?;
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Could not locate current executable: {e}"))?;

        let bin_dir = home.join(".local/bin");
        let target_bin = bin_dir.join("resona");
        fs::create_dir_all(&bin_dir)
            .map_err(|e| format!("Failed to create {}: {e}", bin_dir.display()))?;

        if !same_path(&current_exe, &target_bin) {
            let tmp_bin = bin_dir.join(".resona-install.tmp");
            fs::copy(&current_exe, &tmp_bin).map_err(|e| {
                format!(
                    "Failed to copy binary to {}: {e}",
                    target_bin.display()
                )
            })?;
            fs::set_permissions(&tmp_bin, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Failed to set executable permissions: {e}"))?;
            fs::rename(&tmp_bin, &target_bin).map_err(|e| {
                let _ = fs::remove_file(&tmp_bin);
                format!("Failed to install {}: {e}", target_bin.display())
            })?;
        } else {
            let _ = fs::set_permissions(&target_bin, fs::Permissions::from_mode(0o755));
        }

        let svg_dir = home.join(".local/share/icons/hicolor/scalable/apps");
        let png_dir = home.join(".local/share/icons/hicolor/256x256/apps");
        let apps_dir = home.join(".local/share/applications");

        fs::create_dir_all(&svg_dir)
            .map_err(|e| format!("Failed to create {}: {e}", svg_dir.display()))?;
        fs::create_dir_all(&png_dir)
            .map_err(|e| format!("Failed to create {}: {e}", png_dir.display()))?;
        fs::create_dir_all(&apps_dir)
            .map_err(|e| format!("Failed to create {}: {e}", apps_dir.display()))?;

        fs::write(svg_dir.join("resona.svg"), RESONA_SVG)
            .map_err(|e| format!("Failed to write scalable icon: {e}"))?;
        fs::write(png_dir.join("resona.png"), RESONA_PNG_256)
            .map_err(|e| format!("Failed to write 256px icon: {e}"))?;

        let desktop_path = apps_dir.join("resona.desktop");
        fs::write(&desktop_path, format_desktop_entry(&target_bin))
            .map_err(|e| format!("Failed to write {}: {e}", desktop_path.display()))?;

        // Clean up legacy desktop entry if present.
        let legacy_desktop = apps_dir.join("yt-music-fast.desktop");
        if legacy_desktop.exists() {
            let _ = fs::remove_file(&legacy_desktop);
        }

        refresh_desktop_caches(&home);

        Ok(format!(
            "Resona installed to Applications menu ({}).",
            target_bin.display()
        ))
    }

    pub(super) fn uninstall_app() -> Result<String, String> {
        let home = home_dir()?;
        let files = [
            home.join(".local/share/applications/resona.desktop"),
            home.join(".local/share/applications/yt-music-fast.desktop"),
            home.join(".local/share/icons/hicolor/scalable/apps/resona.svg"),
            home.join(".local/share/icons/hicolor/256x256/apps/resona.png"),
            home.join(".local/bin/resona"),
            home.join(".local/bin/resona.old"),
        ];

        for path in &files {
            if path.exists() {
                fs::remove_file(path)
                    .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
            }
        }

        refresh_desktop_caches(&home);

        Ok("Resona uninstalled from Applications menu and ~/.local/bin.".to_owned())
    }

    fn refresh_desktop_caches(home: &Path) {
        let apps_dir = home.join(".local/share/applications");
        let hicolor_dir = home.join(".local/share/icons/hicolor");

        let _ = Command::new("update-desktop-database")
            .arg(&apps_dir)
            .status();
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&hicolor_dir)
            .status();
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::fs;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use super::{is_path_inside_windows_dir, normalize_windows_path};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn install_dir() -> Result<PathBuf, String> {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| "LOCALAPPDATA environment variable is not set.".to_owned())?;
        Ok(PathBuf::from(local_app_data).join("Resona"))
    }

    pub(super) fn is_installed_as_app() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let Ok(dir) = install_dir() else {
            return false;
        };
        is_path_inside_windows_dir(&exe, &dir)
    }

    pub(super) fn install_app() -> Result<String, String> {
        let dir = install_dir()?;
        let target_exe = dir.join("resona.exe");
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Could not locate current executable: {e}"))?;

        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;

        if normalize_windows_path(&current_exe) != normalize_windows_path(&target_exe) {
            if target_exe.exists() {
                let mut old_os = target_exe.as_os_str().to_os_string();
                old_os.push(".old");
                let old_exe = PathBuf::from(old_os);
                let _ = fs::remove_file(&old_exe);
                let _ = fs::rename(&target_exe, &old_exe);
            }
            fs::copy(&current_exe, &target_exe).map_err(|e| {
                format!("Failed to copy Resona to {}: {e}", target_exe.display())
            })?;
        }

        let ps_script = r#"
$ErrorActionPreference = 'Stop'
$exe = $env:RESONA_EXE
$dir = $env:RESONA_DIR
$ver = $env:RESONA_VERSION

$wsh = New-Object -ComObject WScript.Shell

$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
if (-not (Test-Path $startMenu)) { New-Item -ItemType Directory -Path $startMenu -Force | Out-Null }
$scStart = $wsh.CreateShortcut((Join-Path $startMenu 'Resona.lnk'))
$scStart.TargetPath = $exe
$scStart.WorkingDirectory = $dir
$scStart.IconLocation = "$exe,0"
$scStart.Description = 'Resona - Native YouTube Music Studio'
$scStart.Save()

$desktop = [Environment]::GetFolderPath('Desktop')
if ([string]::IsNullOrWhiteSpace($desktop)) { $desktop = Join-Path $env:USERPROFILE 'Desktop' }
if (Test-Path $desktop) {
    $scDesk = $wsh.CreateShortcut((Join-Path $desktop 'Resona.lnk'))
    $scDesk.TargetPath = $exe
    $scDesk.WorkingDirectory = $dir
    $scDesk.IconLocation = "$exe,0"
    $scDesk.Description = 'Resona - Native YouTube Music Studio'
    $scDesk.Save()
}

$regKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Resona'
New-Item -Path $regKey -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'DisplayName' -Value 'Resona' -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'DisplayVersion' -Value $ver -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'Publisher' -Value 'Grinnazar' -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'DisplayIcon' -Value "$exe,0" -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'InstallLocation' -Value $dir -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'UninstallString' -Value "`"$exe`" --uninstall" -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'NoModify' -Value 1 -PropertyType DWord -Force | Out-Null
New-ItemProperty -Path $regKey -Name 'NoRepair' -Value 1 -PropertyType DWord -Force | Out-Null
"#;

        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-Command",
                ps_script,
            ])
            .env("RESONA_EXE", &target_exe)
            .env("RESONA_DIR", &dir)
            .env("RESONA_VERSION", env!("CARGO_PKG_VERSION"))
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to invoke PowerShell for app registration: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(format!("Windows app registration failed: {stderr}"));
        }

        Ok("Resona installed to Start Menu, Desktop, and Apps & Features.".to_owned())
    }

    pub(super) fn uninstall_app() -> Result<String, String> {
        let dir = install_dir()?;
        let target_exe = dir.join("resona.exe");

        let ps_cleanup = r#"
$ErrorActionPreference = 'SilentlyContinue'
$paths = @(
    (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Resona.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Programs')) 'Resona.lnk'),
    (Join-Path $env:USERPROFILE 'Desktop\Resona.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Resona.lnk')
)
foreach ($p in $paths) {
    if ($p -and (Test-Path $p)) { Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue }
}
Remove-Item -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Resona' -Recurse -Force -ErrorAction SilentlyContinue
"#;

        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-Command",
                ps_cleanup,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let running_from_install = std::env::current_exe()
            .map(|exe| is_path_inside_windows_dir(&exe, &dir))
            .unwrap_or(false);

        if running_from_install {
            let deferred_rm = "Start-Sleep -Milliseconds 800; \
                Remove-Item -LiteralPath $env:RESONA_EXE -Force -ErrorAction SilentlyContinue; \
                Remove-Item -LiteralPath ($env:RESONA_EXE + '.old') -Force -ErrorAction SilentlyContinue; \
                Remove-Item -LiteralPath $env:RESONA_DIR -Force -ErrorAction SilentlyContinue";
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    deferred_rm,
                ])
                .env("RESONA_EXE", &target_exe)
                .env("RESONA_DIR", &dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        } else {
            let _ = fs::remove_file(&target_exe);
            let mut old_os = target_exe.as_os_str().to_os_string();
            old_os.push(".old");
            let _ = fs::remove_file(PathBuf::from(old_os));
            let _ = fs::remove_dir(&dir);
        }

        Ok("Resona uninstalled from Start Menu, Desktop, and Apps & Features.".to_owned())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    pub(super) fn is_installed_as_app() -> bool {
        false
    }

    pub(super) fn install_app() -> Result<String, String> {
        Err("Native app installation is only supported on Linux and Windows.".to_owned())
    }

    pub(super) fn uninstall_app() -> Result<String, String> {
        Err("Native app uninstallation is only supported on Linux and Windows.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn desktop_entry_formats_plain_and_spaced_paths() {
        let plain = format_desktop_entry(Path::new("/home/alice/.local/bin/resona"));
        assert!(plain.contains("Name=Resona\n"));
        assert!(plain.contains("Exec=/home/alice/.local/bin/resona\n"));
        assert!(plain.contains("Icon=resona\n"));
        assert!(plain.contains("StartupWMClass=resona\n"));
        assert!(plain.contains("Terminal=false\n"));

        let spaced = format_desktop_entry(Path::new("/home/alice smith/.local/bin/resona"));
        assert!(spaced.contains("Exec=\"/home/alice smith/.local/bin/resona\"\n"));
    }

    #[test]
    fn windows_install_dir_detection_is_case_insensitive() {
        let dir = Path::new(r"C:\Users\Alice\AppData\Local\Resona");
        assert!(is_path_inside_windows_dir(
            Path::new(r"\\?\c:\users\alice\appdata\local\resona\Resona.exe"),
            dir
        ));
        assert!(!is_path_inside_windows_dir(
            Path::new(r"C:\Users\Alice\Downloads\resona.exe"),
            dir
        ));
        assert!(!is_path_inside_windows_dir(
            Path::new(r"C:\Users\Alice\AppData\Local\ResonaExtra\resona.exe"),
            dir
        ));
    }
}
