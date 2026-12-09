//! Writes the installer's name into a copy of the program, where `crates/jq-app/src/update/bundle.rs` reads it (as
//! the Tauri bundler marked its builds): the marker's text must be found exactly once.

use std::path::Path;

use crate::Result;

/// The marker as the build leaves it: the prefix and `unknown`, 8 bytes padded with spaces.
const UNMARKED: &[u8] = b"JQ_PLAYER_BUNDLE_TYPE:unknown ";
const PREFIX_LEN: usize = 22;

/// `bytes` with the marker saying `installer` (`nsis`, `msi`, `appimage`, `deb`).
pub fn mark(bytes: &[u8], installer: &str) -> Result<Vec<u8>> {
    let value = format!("{installer:<8}");
    if value.len() != UNMARKED.len() - PREFIX_LEN {
        return Err(format!("installer name too long: {installer}"));
    }
    let mut found = bytes.windows(UNMARKED.len()).enumerate().filter(|(_, window)| *window == UNMARKED);
    let Some((at, _)) = found.next() else {
        return Err("the program has no installer marker (was it built from crates/jq-app?)".into());
    };
    if found.next().is_some() {
        return Err("the program has the installer marker more than once".into());
    }
    let mut marked = bytes.to_vec();
    marked[at + PREFIX_LEN..at + UNMARKED.len()].copy_from_slice(value.as_bytes());
    Ok(marked)
}

/// Copies the program `from` to `to`, marked for `installer`.
pub fn copy_marked(from: &Path, to: &Path, installer: &str) -> Result {
    let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let marked = mark(&bytes, installer)?;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(to, marked).map_err(|e| format!("{}: {e}", to.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_one_marker() {
        let program = [b"head".as_slice(), UNMARKED, b"tail"].concat();
        let marked = mark(&program, "msi").unwrap();
        assert_eq!(marked, [b"head".as_slice(), b"JQ_PLAYER_BUNDLE_TYPE:msi     ", b"tail"].concat());
        assert!(mark(&marked, "nsis").is_err(), "a marked copy has no unmarked marker left");
        assert!(mark(&[UNMARKED, UNMARKED].concat(), "deb").is_err());
        assert!(mark(&program, "something").is_err());
    }
}
