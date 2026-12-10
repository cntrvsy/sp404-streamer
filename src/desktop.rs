//! Self-installing XDG desktop entry and icon assets for Linux/Wayland compositors.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Reverse-DNS application ID shared across `.desktop`, PipeWire, Ghostty, and Wayland compositors.
pub const APP_ID: &str = "io.github.sp404_streamer";

const ICON_SVG: &[u8] = include_bytes!("../assets/sp404-streamer.svg");
const ICON_256_PNG: &[u8] = include_bytes!("../assets/icon-256.png");
const ICON_128_PNG: &[u8] = include_bytes!("../assets/sp404-streamer.png");

/// Paths written when installing user XDG desktop integration.
#[derive(Debug, Clone)]
pub struct InstallPaths {
    pub desktop_file: PathBuf,
    pub svg_icon: PathBuf,
    pub png_256_icon: PathBuf,
    pub png_128_icon: PathBuf,
}

impl InstallPaths {
    fn for_data_dir(data_dir: &Path) -> Self {
        let hicolor = data_dir.join("icons/hicolor");
        Self {
            desktop_file: data_dir.join(format!("applications/{APP_ID}.desktop")),
            svg_icon: hicolor.join(format!("scalable/apps/{APP_ID}.svg")),
            png_256_icon: hicolor.join(format!("256x256/apps/{APP_ID}.png")),
            png_128_icon: hicolor.join(format!("128x128/apps/{APP_ID}.png")),
        }
    }
}

/// Returns `true` when executed from inside a mounted Linux AppImage.
pub fn is_running_as_appimage() -> bool {
    std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty())
}

fn resolve_self_exe_from(appimage: Option<OsString>, current_exe: PathBuf) -> PathBuf {
    match appimage {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => current_exe,
    }
}

/// Resolves the persistent executable path, preferring `$APPIMAGE` over `/tmp/.mount_*`.
pub fn resolve_self_exe() -> io::Result<PathBuf> {
    Ok(resolve_self_exe_from(
        std::env::var_os("APPIMAGE"),
        std::env::current_exe()?,
    ))
}

/// Resolves `$XDG_DATA_HOME` or falls back to `$HOME/.local/share`.
pub fn resolve_xdg_data_dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home).join(".local/share"));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Neither XDG_DATA_HOME nor HOME is set",
    ))
}

fn format_exec_path(exe: &Path) -> String {
    let raw = exe.to_string_lossy();
    if raw.chars().any(char::is_whitespace) || raw.contains('"') {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        raw.into_owned()
    }
}

/// Generates the `.desktop` entry contents targeting `exe_cmd --window`.
pub fn render_desktop_entry(exe_cmd: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Name=SP-404MKII Streamer\n\
         Comment=Stream Roland SP-404MKII audio live in stereo on Linux\n\
         Exec={exe_cmd} --window\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Type=Application\n\
         Categories=AudioVideo;Audio;Mixer;\n\
         StartupWMClass={APP_ID}\n\
         StartupNotify=true\n\
         Keywords=sp404;roland;sampler;discord;stream;pipewire;audio;\n"
    )
}

fn refresh_xdg_caches(data_dir: &Path) {
    let hicolor = data_dir.join("icons/hicolor");
    let apps = data_dir.join("applications");
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(&hicolor)
        .output();
    let _ = Command::new("update-desktop-database").arg(&apps).output();
}

fn write_asset(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)
}

/// Writes embedded icons and `.desktop` entry into the specified XDG data directory.
pub fn install_desktop_integration_to(data_dir: &Path, exe: &Path) -> io::Result<InstallPaths> {
    let paths = InstallPaths::for_data_dir(data_dir);
    write_asset(&paths.svg_icon, ICON_SVG)?;
    write_asset(&paths.png_256_icon, ICON_256_PNG)?;
    write_asset(&paths.png_128_icon, ICON_128_PNG)?;

    let exec_cmd = format_exec_path(exe);
    let desktop_contents = render_desktop_entry(&exec_cmd);
    write_asset(&paths.desktop_file, desktop_contents.as_bytes())?;

    Ok(paths)
}

/// Installs embedded icons and `.desktop` entry into the user's XDG data directory and refreshes caches.
pub fn install_desktop_integration(exe: &Path) -> io::Result<InstallPaths> {
    let data_dir = resolve_xdg_data_dir()?;
    let paths = install_desktop_integration_to(&data_dir, exe)?;
    refresh_xdg_caches(&data_dir);
    Ok(paths)
}

/// Silently installs missing XDG icons/`.desktop` integration on first `--window` launch.
pub fn ensure_desktop_integration_installed(exe: &Path) {
    if is_running_as_appimage() {
        return;
    }
    let Ok(data_dir) = resolve_xdg_data_dir() else {
        return;
    };
    let paths = InstallPaths::for_data_dir(&data_dir);
    if paths.desktop_file.is_file() && paths.svg_icon.is_file() {
        return;
    }
    if install_desktop_integration_to(&data_dir, exe).is_ok() {
        refresh_xdg_caches(&data_dir);
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Removes installed XDG icons and `.desktop` entry from the specified XDG data directory.
pub fn uninstall_desktop_integration_from(data_dir: &Path) -> io::Result<()> {
    let paths = InstallPaths::for_data_dir(data_dir);
    remove_if_exists(&paths.desktop_file)?;
    remove_if_exists(&paths.svg_icon)?;
    remove_if_exists(&paths.png_256_icon)?;
    remove_if_exists(&paths.png_128_icon)?;
    Ok(())
}

/// Removes installed XDG icons and `.desktop` entry from the user's XDG data directory.
pub fn uninstall_desktop_integration() -> io::Result<()> {
    let data_dir = resolve_xdg_data_dir()?;
    uninstall_desktop_integration_from(&data_dir)?;
    refresh_xdg_caches(&data_dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_install_and_uninstall_desktop_integration_in_temp_dir() {
        let unique = format!(
            "sp404_desktop_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let temp_root = std::env::temp_dir().join(unique);
        let exe = Path::new("/opt/my bin/sp404-streamer");

        let paths = install_desktop_integration_to(&temp_root, exe).unwrap();
        assert!(paths.desktop_file.is_file());
        assert!(paths.svg_icon.is_file());
        assert!(paths.png_256_icon.is_file());
        assert!(paths.png_128_icon.is_file());

        let desktop_text = fs::read_to_string(&paths.desktop_file).unwrap();
        assert!(desktop_text.contains(&format!("Icon={APP_ID}")));
        assert!(desktop_text.contains(&format!("StartupWMClass={APP_ID}")));
        assert!(desktop_text.contains("Exec=\"/opt/my bin/sp404-streamer\" --window"));

        uninstall_desktop_integration_from(&temp_root).unwrap();
        assert!(!paths.desktop_file.exists());
        assert!(!paths.svg_icon.exists());
        assert!(!paths.png_256_icon.exists());
        assert!(!paths.png_128_icon.exists());

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn test_resolve_self_exe_prefers_appimage_env() {
        let current = PathBuf::from("/tmp/.mount_sp404XYZ/usr/bin/sp404-streamer");
        let appimage = PathBuf::from("/home/user/Applications/sp404-streamer-x86_64.AppImage");

        assert_eq!(
            resolve_self_exe_from(Some(appimage.as_os_str().to_os_string()), current.clone()),
            appimage
        );
        assert_eq!(
            resolve_self_exe_from(Some(OsString::new()), current.clone()),
            current
        );
        assert_eq!(resolve_self_exe_from(None, current.clone()), current);
    }
}
