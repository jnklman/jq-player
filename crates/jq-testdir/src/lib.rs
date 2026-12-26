//! Folders for tests, which go with the test that made them.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Removed when the thread that made them ends. Each test runs on a thread of its own, so that is its end, also if it
/// failed.
struct Made(Vec<PathBuf>);

impl Drop for Made {
    fn drop(&mut self) {
        for path in &self.0 {
            // (Often the test has removed it already.)
            let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
    }
}

thread_local! {
    static MADE: RefCell<Made> = const { RefCell::new(Made(Vec::new())) };
}

/// A new, empty folder in the system's temporary one, with `name` in its name. Call it on the test's own thread, as it
/// is removed when that ends.
pub fn folder(name: &str) -> PathBuf {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("{name}-{}-{number}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    removed_later(&dir);
    dir
}

/// Has a file or folder that something else makes at `path` removed as well.
pub fn removed_later(path: &Path) {
    MADE.with_borrow_mut(|made| made.0.push(path.to_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_goes_with_its_thread_also_after_a_panic() {
        for fails in [false, true] {
            let (tell, told) = std::sync::mpsc::channel();
            let ended = std::thread::spawn(move || {
                let dir = folder("jq-testdir");
                std::fs::write(dir.join("file"), b"content").unwrap();
                let file = dir.with_extension("lock");
                std::fs::write(&file, b"").unwrap();
                removed_later(&file);
                tell.send((dir, file)).unwrap();
                assert!(!fails, "as a failing test");
            })
            .join();
            let (dir, file) = told.recv().unwrap();
            assert_eq!(ended.is_err(), fails);
            assert!(!dir.exists() && !file.exists());
        }
    }
}
