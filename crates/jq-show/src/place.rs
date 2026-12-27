//! Where the files stored in a show are on this computer.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::paths;

/// The media folder, and for a show sent by another computer where the files are that it has outside its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MediaPlace {
    pub dir: PathBuf,
    pub outside: Option<Arc<Outside>>,
}

/// The files of another computer's show that its media folder does not hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Outside {
    /// Their folder here.
    pub folder: PathBuf,
    pub which: Apart,
}

/// Which files are kept apart, by their stored paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Apart {
    /// All that a show from elsewhere has outside its media folder, but these, which this computer has where it says.
    AllBut(BTreeSet<String>),
    /// Only these: others are this computer's own.
    Only(BTreeSet<String>),
}

impl Default for Apart {
    fn default() -> Self {
        Self::AllBut(BTreeSet::new())
    }
}

impl From<PathBuf> for MediaPlace {
    fn from(dir: PathBuf) -> Self {
        Self { dir, outside: None }
    }
}

impl MediaPlace {
    /// Where the file `stored` is: with [`Apart::AllBut`] never anywhere but in the two folders, whatever `stored` says,
    /// except those named there.
    pub fn resolve(&self, stored: &str) -> PathBuf {
        self.elsewhere(stored).unwrap_or_else(|| paths::resolve(&self.dir, stored))
    }

    /// Where the file `stored` is if that is not where the show says.
    pub fn elsewhere(&self, stored: &str) -> Option<PathBuf> {
        let outside = self.outside.as_ref()?;
        let kept_apart = match &outside.which {
            Apart::AllBut(own) => !is_inside(stored) && !own.contains(stored),
            Apart::Only(those) => those.contains(stored),
        };
        kept_apart.then(|| outside.folder.join(outside_name(stored)))
    }

    /// The same place for a show that is edited here from now on, which has the files `stored`: whatever is added is this
    /// computer's own.
    pub fn as_own<'a>(&self, stored: impl IntoIterator<Item = &'a String>) -> Self {
        let Some(outside) = &self.outside else { return self.clone() };
        let those = stored.into_iter().filter(|stored| self.elsewhere(stored).is_some()).cloned().collect();
        let outside = Outside { folder: outside.folder.clone(), which: Apart::Only(those) };
        Self { dir: self.dir.clone(), outside: Some(Arc::new(outside)) }
    }

    /// The path below the media folder by which a show finds the file `stored` that is kept apart here; `None`: it finds
    /// it by `stored` itself.
    pub fn inside(&self, stored: &str) -> Option<String> {
        paths::relativize(&self.dir, &self.elsewhere(stored)?)
    }
}

/// Whether `stored` can only be a file below the media folder on this system.
pub fn is_inside(stored: &str) -> bool {
    is_inside_on(stored, cfg!(windows))
}

fn is_inside_on(stored: &str, windows: bool) -> bool {
    let drive = matches!(stored.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if drive || stored.starts_with(['/', '\\']) || stored.contains('\0') || stored.is_empty() {
        return false;
    }
    let mut parts = stored.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".").peekable();
    parts.peek().is_some() && parts.all(|part| part != ".." && (!windows || is_windows_name(part)))
}

/// Whether Windows takes `name` for a file as it is.
fn is_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let digit = |rest: &str| {
        matches!(rest.chars().next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.chars().count() == 1
    };
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || stem.strip_prefix("COM").or(stem.strip_prefix("LPT")).is_some_and(digit);
    !device && !name.ends_with(['.', ' ']) && !name.contains(is_refused)
}

/// Not in a file name on Windows.
fn is_refused(char: char) -> bool {
    char.is_control() || matches!(char, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\')
}

/// The name for a file from outside the media folder: always the same for the same `stored`, and another for each.
fn outside_name(stored: &str) -> String {
    // (FNV-1a: it has to stay the same with every version of the program.)
    let hash = stored.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let name = paths::file_name(stored).replace(is_refused, "_");
    let name = name.trim_end_matches(['.', ' ']);
    // Its end has the extension.
    let skip = name.chars().count().saturating_sub(60);
    let end: String = name.chars().skip(skip).collect();
    format!("{hash:016x}-{end}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn only_plain_relative_paths_are_inside() {
        for stored in ["a.wav", "Act 1/song.wav", "a\\b.wav", "./a.wav", "Größe.wav", "...x/a.wav"] {
            assert!(is_inside_on(stored, true) && is_inside_on(stored, false), "{stored}");
        }
        for stored in [
            "",
            "/",
            ".",
            "/etc/passwd",
            "\\\\server\\share\\a.wav",
            "C:\\a.wav",
            "c:a.wav",
            "../a.wav",
            "a/../../b",
            "a\\..\\..\\b",
            "a\0b",
        ] {
            assert!(!is_inside_on(stored, true) && !is_inside_on(stored, false), "{stored}");
        }
        for stored in
            ["NUL", "con.wav", "a/Com1.txt", "LPT³", "a.", "a /b.wav", "what?.wav", "ab:c.wav", "x\u{1}"]
        {
            assert!(!is_inside_on(stored, true), "{stored}");
            assert!(is_inside_on(stored, false), "{stored}");
        }
        assert!(is_inside_on("COM10.wav", true) && is_inside_on("console.wav", true));
    }

    #[test]
    fn files_from_outside_are_kept_apart() {
        let which = Apart::AllBut(["/sounds/own.wav".to_owned()].into());
        let outside = Outside { folder: "/m/out".into(), which };
        let place = MediaPlace { dir: "/m".into(), outside: Some(Arc::new(outside)) };
        assert_eq!(place.resolve("a/b.wav"), Path::new("/m/a/b.wav"));
        assert_eq!(place.resolve("/sounds/own.wav"), Path::new("/sounds/own.wav"));
        let other = place.resolve("/sounds/a.wav");
        assert_eq!(other.parent(), Some(Path::new("/m/out")));
        assert_eq!(other, Path::new("/m/out/051dfd2b1ba5bcd2-a.wav"));
        assert_ne!(other, place.resolve("/other/a.wav"));
        assert_eq!(place.inside("/sounds/a.wav").as_deref(), Some("out/051dfd2b1ba5bcd2-a.wav"));
        assert_eq!((place.inside("/sounds/own.wav"), place.inside("a.wav")), (None, None));
        for stored in
            ["../../x", "C:\\..\\x?.wav", "/", "..", "/a/\u{0}", &format!("/{}.wav", "ü".repeat(500))]
        {
            let path = place.resolve(stored);
            assert_eq!(path.parent(), Some(Path::new("/m/out")), "{stored}");
            assert!(path.file_name().unwrap().len() < 200);
        }
        // Edited here, only those it had are.
        let had = ["/sounds/a.wav".to_owned(), "a.wav".to_owned()];
        let edited = place.as_own(&had);
        assert_eq!(edited.resolve("/sounds/a.wav"), other);
        assert_eq!(edited.as_own(&had), edited);
        assert_eq!(edited.resolve("/sounds/new.wav"), Path::new("/sounds/new.wav"));
        // Of this computer's own shows they are taken as they are.
        assert_eq!(
            MediaPlace::from(PathBuf::from("/m")).resolve("/sounds/a.wav"),
            Path::new("/sounds/a.wav")
        );
    }
}
