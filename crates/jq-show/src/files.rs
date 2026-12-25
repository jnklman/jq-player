//! Writing files so that a crash or a full disk never leaves half of one, and keeping those that cannot be read. For
//! every file of the program, not only shows.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// [`write_atomic`] into a folder made if it is missing; the error names what could not be written.
pub fn write_with_folder(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    write_atomic(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes a temporary file next to `path`, then renames it over `path`.
/// The temporary name keeps the whole file name and adds the process id and a
/// counter (`Show.jqshow.1234.0.tmp`), so neither files differing only in
/// their extension nor concurrent writers (two app instances, two threads)
/// share it. The temporary file is removed if writing fails.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut tmp = path.as_os_str().to_owned();
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    tmp.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copies a file that cannot be read to `<path>.bak` (over an older one),
/// before its next version is written over it. Returns the copy; `None` if
/// there is nothing to copy or copying failed.
pub fn keep_backup(path: &Path) -> Option<PathBuf> {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    fs::copy(path, &backup).ok().map(|_| backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::tests::tempdir;

    #[test]
    fn write_atomic_leaves_no_temp_files_and_replaces() {
        let dir = tempdir("atomic");
        let path = dir.join("a.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        // Failure (target is a directory) removes the temp file.
        let target = dir.join("d");
        fs::create_dir(&target).unwrap();
        assert!(write_atomic(&target, b"x").is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }
}
