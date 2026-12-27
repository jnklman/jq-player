//! Writing files so that a crash or a full disk never leaves half of one, and keeping those that cannot be read. For
//! every file of the program, not only shows.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::paths::real_or_given;

/// [`write_atomic`] into a folder made if it is missing; the error names what could not be written.
pub fn write_with_folder(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    write_atomic(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

/// What the program keeps in the JSON file `path`; the default if there is none. What cannot be read costs only itself
/// ([`readable_part`]), and a copy of such a file is kept, as the next change is written over it.
pub fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        text => text.unwrap_or_default(),
    };
    if let Ok(whole) = serde_json::from_slice(&text) {
        return whole;
    }
    keep_backup(path);
    let Ok(mut json) = serde_json::from_slice::<Value>(&text) else { return T::default() };
    readable_part(&mut json, &|value| T::deserialize(value).is_ok());
    T::deserialize(json).unwrap_or_default()
}

/// Writes what [`read_json`] reads; the error names what could not be written.
pub fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(value).map_err(|e| format!("{}: {e}", path.display()))?;
    write_with_folder(path, &text)
}

/// Leaves of `value` only what can be read: `fits` says whether a value in
/// its place can. Of an object that cannot, each field is tried alone, and of
/// a list each item; what cannot be read even so goes (and the program uses
/// the default in its place). False if nothing of `value` can be read.
pub fn readable_part(value: &mut Value, fits: &dyn Fn(&Value) -> bool) -> bool {
    if fits(value) {
        return true;
    }
    match value {
        Value::Object(map) => map.retain(|key, field| {
            readable_part(field, &|field| {
                fits(&Value::Object(Map::from_iter([(key.clone(), field.clone())])))
            })
        }),
        Value::Array(items) => {
            items.retain_mut(|item| readable_part(item, &|item| fits(&Value::Array(vec![item.clone()]))))
        }
        _ => return false,
    }
    fits(value)
}

/// Writes a temporary file next to `path`, then renames it over `path`.
/// The temporary name keeps the whole file name and adds the process id and a
/// counter (`Show.jqshow.1234.0.tmp`), so neither files differing only in
/// their extension nor concurrent writers (two app instances, two threads)
/// share it. The temporary file is removed if writing fails. Where `path` is a
/// link, the file it leads to is replaced, not the link.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    replace(path, data, true, false)
}

/// [`write_atomic`] for what nobody but the user may read, where the system knows such a thing (elsewhere the folder it is
/// in has to see to that).
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    replace(path, data, true, true)
}

/// [`write_atomic`] without waiting for the disk, for what can be made again: readers never see half of it, but a power
/// failure may leave it damaged.
pub fn write_cached(path: &Path, data: &[u8]) -> std::io::Result<()> {
    replace(path, data, false, false)
}

fn replace(path: &Path, data: &[u8], sync: bool, private: bool) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // One that leads nowhere is replaced.
    let real = path.is_symlink().then(|| real_or_given(path));
    let path = real.as_deref().unwrap_or(path);
    let mut tmp = path.as_os_str().to_owned();
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    tmp.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    #[cfg(not(unix))]
    let _ = private;
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let mut f = options.open(&tmp)?;
        f.write_all(data)?;
        if sync {
            f.sync_all()?;
        }
        drop(f);
        // As the file it takes the place of; where that cannot be, the content counts.
        #[cfg(unix)]
        if !private && let Ok(before) = fs::metadata(path) {
            let _ = fs::set_permissions(&tmp, before.permissions());
        }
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

    #[cfg(unix)]
    #[test]
    fn a_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let path = tempdir("mode").join("a.json");
        write_atomic(&path, b"one").unwrap();
        for mode in [0o664, 0o600] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            write_atomic(&path, b"two").unwrap();
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, mode);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_only_the_users() {
        use std::os::unix::fs::PermissionsExt;
        let path = tempdir("private").join("a.json");
        write_atomic(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"two");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_behind_a_link_is_written_and_the_link_stays() {
        use std::os::unix::fs::symlink;
        let dir = tempdir("link");
        fs::create_dir(dir.join("real")).unwrap();
        let (real, link) = (dir.join("real/a.json"), dir.join("a.json"));
        fs::write(&real, b"one").unwrap();
        symlink("real/a.json", &link).unwrap();
        write_atomic(&link, b"two").unwrap();
        assert_eq!((fs::read(&real).unwrap(), link.is_symlink()), (b"two".to_vec(), true));
        assert_eq!(fs::read_dir(dir.join("real")).unwrap().count(), 1);
        fs::remove_file(&real).unwrap();
        write_atomic(&link, b"three").unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"three", "a link that leads nowhere");
    }

    #[test]
    fn what_cannot_be_read_of_a_json_file_costs_only_itself() {
        let dir = tempdir("json");
        let (path, backup) = (dir.join("a.json"), dir.join("a.json.bak"));
        assert_eq!(read_json::<Vec<u8>>(&path), [0; 0], "no file yet");
        write_json(&path, &[1, 2]).unwrap();
        assert_eq!(read_json::<Vec<u8>>(&path), [1, 2]);
        assert!(!backup.exists());
        for (text, read) in [(r#"[1, "two", 3]"#, vec![1, 3]), ("[1, 2", vec![]), ("{}", vec![])] {
            fs::write(&path, text).unwrap();
            assert_eq!(read_json::<Vec<u8>>(&path), read);
            assert_eq!(fs::read_to_string(&backup).unwrap(), text);
        }
    }
}
