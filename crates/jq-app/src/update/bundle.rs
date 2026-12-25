//! Which installer this copy came from, and so which file of a release replaces it. The packaging (`xtask bundle`)
//! writes it into the program file: [`MARKER`] says `unknown` in a build of its own and the installer's name in a
//! packaged one, as the Tauri bundler marked its builds. The marker's text is the packaging's to find: keep it in step
//! with `xtask/src/marker.rs`.

/// The prefix and an 8-byte value, padded with spaces.
const PREFIX_LEN: usize = 22;
const MARKER_LEN: usize = PREFIX_LEN + 8;

/// Kept in the program file however little it is read; read through a volatile load, so the compiler cannot fold
/// the `unknown` it sees here into the code.
#[used]
static MARKER: [u8; MARKER_LEN] = *b"JQ_PLAYER_BUNDLE_TYPE:unknown ";

/// An installer the updater can replace this copy with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bundle {
    Nsis,
    Msi,
    AppImage,
    Deb,
}

impl Bundle {
    /// The installer's name in `latest.json`'s targets (Tauri's `{{bundle_type}}`).
    pub fn name(self) -> &'static str {
        match self {
            Bundle::Nsis => "nsis",
            Bundle::Msi => "msi",
            Bundle::AppImage => "appimage",
            Bundle::Deb => "deb",
        }
    }

    /// The targets of `latest.json` to look for, in order: `{os}-{arch}-{installer}`, then `{os}-{arch}` (as Tauri's
    /// updater looks them up).
    pub fn targets(self) -> [String; 2] {
        let base = system_target();
        [format!("{base}-{}", self.name()), base]
    }
}

/// The system's target in `latest.json`: `{os}-{arch}`.
pub fn system_target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The installer this copy came from; `None` in a build of its own (development, `cargo build --release`).
pub fn current() -> Option<Bundle> {
    // SAFETY: a plain read of a static's bytes.
    let marker = unsafe { std::ptr::read_volatile(&raw const MARKER) };
    parse(&marker)
}

fn parse(marker: &[u8; MARKER_LEN]) -> Option<Bundle> {
    match marker[PREFIX_LEN..].trim_ascii_end() {
        b"nsis" => Some(Bundle::Nsis),
        b"msi" => Some(Bundle::Msi),
        b"appimage" => Some(Bundle::AppImage),
        b"deb" => Some(Bundle::Deb),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_of_its_own_has_no_installer() {
        assert_eq!(current(), None);
    }

    #[test]
    fn reads_what_the_packaging_writes() {
        let marked = |value: &str| {
            let mut marker = MARKER;
            marker[PREFIX_LEN..].copy_from_slice(format!("{value:<8}").as_bytes());
            parse(&marker)
        };
        assert_eq!(marked("nsis"), Some(Bundle::Nsis));
        assert_eq!(marked("msi"), Some(Bundle::Msi));
        assert_eq!(marked("appimage"), Some(Bundle::AppImage));
        assert_eq!(marked("deb"), Some(Bundle::Deb));
        assert_eq!(marked("rpm"), None);
    }

    #[test]
    fn looks_for_its_installer_then_the_system() {
        let [own, system] = Bundle::Msi.targets();
        assert!(own.ends_with("-msi"), "{own}");
        assert_eq!(own, format!("{system}-msi"));
    }
}
