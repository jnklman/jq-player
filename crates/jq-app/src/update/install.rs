//! Installs a downloaded, verified update the way Tauri's updater did, so the installers see the same calls:
//!
//! - NSIS: runs the installer with `/P /UPDATE /R` (passive, an update: keeps the shortcuts, starts the program
//!   again) and ends this program; the installer closes what still runs of it.
//! - MSI: `msiexec /i <file> /passive /promptrestart AUTOLAUNCHAPP=True`, and ends this program.
//! - AppImage: puts the new file in place of the one this copy runs from (`$APPIMAGE`), to be started then.
//! - deb: `pkexec dpkg -i <file>` (the system asks for the password); the installed program is to be started then.
//!
//! A program started again on Linux waits for this one to end first ([`wait_for_previous`]): until then it would find
//! this one running and hand its start over to it.

use std::path::{Path, PathBuf};

use jq_i18n::Detail;

use super::bundle::Bundle;

/// Names the process a restarted program waits for.
#[cfg(target_os = "linux")]
const PREVIOUS_ENV: &str = "JQ_PLAYER_UPDATED_FROM";

/// What the file starts with, by installer.
fn looks_like(bundle: Bundle, bytes: &[u8]) -> bool {
    match bundle {
        // A Windows program (`MZ`).
        Bundle::Nsis => bytes.starts_with(b"MZ"),
        // An OLE compound file.
        Bundle::Msi => bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]),
        // An ELF program.
        Bundle::AppImage => bytes.starts_with(b"\x7fELF"),
        // An `ar` archive.
        Bundle::Deb => bytes.starts_with(b"!<arch>\n"),
    }
}

/// A folder of its own in the temporary folder for the downloaded installer.
fn temp_dir(version: &str) -> std::io::Result<PathBuf> {
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir =
        std::env::temp_dir().join(format!("jq-player-{version}-updater-{}-{stamp}", std::process::id()));
    // Must be new: in a temporary folder all users share, one made before by somebody else could swap the installer.
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

fn io(error: std::io::Error) -> Detail {
    Detail::text(error.to_string())
}

/// Installs `bytes` (the release `version`'s file for `bundle`). With `None` the installer is running and starts the
/// new version itself: the caller ends this program. Else the new version is in place, and what is returned is the
/// program to [`start`] before this one ends, unless this one is to go on.
///
/// The caller ends this program from the main thread: `exit` here, on a background thread, tore down the graphics
/// driver under a frame the main thread was still drawing (a crash on the way out, seen with NVIDIA's on Linux).
pub fn run(bundle: Bundle, version: &str, bytes: &[u8]) -> Result<Option<PathBuf>, Detail> {
    if !looks_like(bundle, bytes) {
        return Err(Detail::UpdateWrongFormat);
    }
    platform::install(bundle, version, bytes)
}

/// Starts the new version `program`, which waits for this one to end.
pub fn start(program: &Path) -> std::io::Result<()> {
    let mut command = std::process::Command::new(program);
    #[cfg(target_os = "linux")]
    command.env(PREVIOUS_ENV, std::process::id().to_string());
    command.spawn().map(drop)
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW;

    use super::*;

    fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain([0]).collect()
    }

    pub fn install(bundle: Bundle, version: &str, bytes: &[u8]) -> Result<Option<PathBuf>, Detail> {
        let (extension, msi) = match bundle {
            Bundle::Nsis => ("exe", false),
            Bundle::Msi => ("msi", true),
            Bundle::AppImage | Bundle::Deb => return Err(Detail::UpdateWrongFormat),
        };
        let dir = temp_dir(version).map_err(io)?;
        let file = dir.join(format!("jQ Player_{version}_installer.{extension}"));
        let started = std::fs::write(&file, bytes).and_then(|()| start(&file, msi));
        if started.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        started.map(|()| None).map_err(io)
    }

    /// Starts the installer `file`; an error also when the operator refuses the elevation.
    fn start(file: &Path, msi: bool) -> std::io::Result<()> {
        let (program, parameters) = if msi {
            let system = std::env::var("SYSTEMROOT")
                .map_or_else(|_| "msiexec.exe".to_owned(), |root| format!(r"{root}\System32\msiexec.exe"));
            (system.into(), format!("/i \"{}\" /passive /promptrestart AUTOLAUNCHAPP=True", file.display()))
        } else {
            (file.as_os_str().to_owned(), "/P /UPDATE /R".to_owned())
        };
        let (program, parameters) = (wide(program), wide(parameters));
        // SAFETY: NUL-terminated wide strings that outlive the call; no window, no folder.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                windows_sys::w!("open"),
                program.as_ptr(),
                parameters.as_ptr(),
                std::ptr::null(),
                SW_SHOW,
            )
        };
        // Values up to 32 are errors.
        if result as isize <= 32 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use super::*;

    pub fn install(bundle: Bundle, version: &str, bytes: &[u8]) -> Result<Option<PathBuf>, Detail> {
        match bundle {
            Bundle::AppImage => replace_appimage(bytes).map(Some),
            Bundle::Deb => install_deb(version, bytes).map(Some),
            Bundle::Nsis | Bundle::Msi => Err(Detail::UpdateWrongFormat),
        }
    }

    /// Writes the new AppImage next to the running one and renames it over it (the running one stays readable until
    /// this program ends); the program to start.
    fn replace_appimage(bytes: &[u8]) -> Result<PathBuf, Detail> {
        let Some(current) = std::env::var_os("APPIMAGE").map(PathBuf::from) else {
            return Err(Detail::UpdateNotBundled);
        };
        let folder = current.parent().unwrap_or(Path::new("."));
        let name = current.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let new = folder.join(format!(".{name}.update-{}", std::process::id()));
        let written = std::fs::write(&new, bytes)
            .and_then(|()| std::fs::metadata(&current))
            .and_then(|meta| {
                let mut permissions = meta.permissions();
                permissions.set_mode(permissions.mode() | 0o755);
                std::fs::set_permissions(&new, permissions)
            })
            .and_then(|()| std::fs::rename(&new, &current));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&new);
            return Err(io(error));
        }
        Ok(current)
    }

    /// Installs the package with the system's password prompt; the program to start.
    fn install_deb(version: &str, bytes: &[u8]) -> Result<PathBuf, Detail> {
        let dir = temp_dir(version).map_err(io)?;
        let package = dir.join("jq-player.deb");
        let status = std::fs::write(&package, bytes)
            .map(|()| Command::new("pkexec").arg("dpkg").arg("-i").arg(&package).status());
        let _ = std::fs::remove_dir_all(&dir);
        match status.map_err(io)? {
            Ok(status) if status.success() => Ok(PathBuf::from("/usr/bin/jq-player")),
            _ => Err(Detail::UpdatePackageFailed),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;

    pub fn install(_: Bundle, _: &str, _: &[u8]) -> Result<Option<PathBuf>, Detail> {
        Err(Detail::UpdateNotBundled)
    }
}

/// For a program the updater started again (Linux): waits until the one it replaces has ended, at most a few
/// seconds. Call first thing, before the start claims the single instance.
pub fn wait_for_previous() {
    #[cfg(target_os = "linux")]
    if let Some(pid) = std::env::var_os(PREVIOUS_ENV) {
        let process = Path::new("/proc").join(pid);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while process.exists() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // SAFETY: called at the start of `main`, before any other thread exists.
        unsafe { std::env::remove_var(PREVIOUS_ENV) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_file_that_is_not_the_installer_expected() {
        assert!(looks_like(Bundle::Nsis, b"MZ\x90\x00"));
        assert!(!looks_like(Bundle::Nsis, b"<html>"));
        assert!(looks_like(Bundle::Msi, &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0]));
        assert!(looks_like(Bundle::AppImage, b"\x7fELF\x02"));
        assert!(looks_like(Bundle::Deb, b"!<arch>\ndebian-binary"));
        assert!(!looks_like(Bundle::Deb, b"\x7fELF"));
        assert_eq!(run(Bundle::Msi, "9.9.9", b"MZ"), Err(Detail::UpdateWrongFormat));
    }
}
