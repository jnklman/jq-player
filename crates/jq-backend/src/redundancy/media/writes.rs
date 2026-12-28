//! Everything the program writes, moves or removes in the media folder of the backup goes through here: nothing outside of
//! that folder is ever touched, wherever a path or a link in it leads.

use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};

use jq_show::paths::{self, real_path};

/// The folder, and all that may be done in it.
#[derive(Clone, Debug)]
pub struct Writes {
    root: PathBuf,
}

impl Writes {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Whether `path` may be written: its folder is really in the media folder, or not there yet. A link in its own place is
    /// as good as a file, as it is moved or removed itself.
    pub fn may(&self, path: &Path) -> bool {
        self.check(path).is_ok()
    }

    fn check(&self, path: &Path) -> Result<()> {
        let refused = || Error::new(ErrorKind::PermissionDenied, "outside the media folder");
        let below = path.strip_prefix(&self.root).map_err(|_| refused())?;
        if below.file_name().is_none() || !below.components().all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(refused());
        }
        let root = real_path(&self.root)?;
        let there = path.ancestors().skip(1).find(|folder| folder.symlink_metadata().is_ok());
        match real_path(there.ok_or_else(refused)?)?.starts_with(root) {
            true => Ok(()),
            false => Err(refused()),
        }
    }

    /// Makes the folder of `path`, but never the media folder itself: that may be on a drive that is not there.
    pub fn make_folder_of(&self, path: &Path) -> Result<()> {
        self.check(path)?;
        path.parent().map_or(Ok(()), std::fs::create_dir_all)
    }

    /// Has `path` written to by somebody else, in place of what is there or after it: not where a link leads.
    pub fn open_way(&self, path: &Path) -> Result<()> {
        self.check(path)?;
        match path.symlink_metadata() {
            Ok(metadata) if !metadata.is_file() => std::fs::remove_file(path),
            _ => Ok(()),
        }
    }

    pub fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        self.check(from)?;
        self.check(to)?;
        std::fs::rename(from, to)
    }

    pub fn remove(&self, path: &Path) -> Result<()> {
        self.check(path)?;
        std::fs::remove_file(path)
    }

    /// Moves the file at `path` into `folder` in the media folder, where it stays; returns where.
    pub fn move_away(&self, path: &Path, folder: &str) -> Result<PathBuf> {
        let folder = self.root.join(folder);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.make_folder_of(&folder.join(&*name))?;
        let to = folder.join(paths::free_name(&folder, &name, |_| false));
        self.rename(path, &to)?;
        Ok(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    #[test]
    fn nothing_outside_the_folder_is_touched() {
        let dir = tempdir("writes");
        let (root, other) = (dir.join("media"), dir.join("other"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("a.wav"), b"mine").unwrap();
        std::fs::write(root.join("a.wav"), b"a").unwrap();
        let writes = Writes::new(root.clone());
        let outside = [other.join("a.wav"), root.join("../other/a.wav"), root.clone(), "a.wav".into()];
        #[cfg(unix)]
        let outside = {
            std::os::unix::fs::symlink(&other, root.join("linked")).unwrap();
            outside.into_iter().chain([root.join("linked/a.wav"), root.join("linked/new/a.wav")])
        };
        for path in outside {
            assert!(!writes.may(&path), "{}", path.display());
            assert!(writes.make_folder_of(&path).is_err());
            assert!(writes.open_way(&path).is_err());
            assert!(writes.remove(&path).is_err());
            assert!(writes.rename(&path, &root.join("b.wav")).is_err());
            assert!(writes.rename(&root.join("a.wav"), &path).is_err());
            assert!(writes.move_away(&path, "replaced").is_err());
        }
        assert_eq!(std::fs::read_dir(&other).unwrap().count(), 1);
        assert_eq!(std::fs::read(other.join("a.wav")).unwrap(), b"mine");
        writes.make_folder_of(&root.join("Act 1/new/a.wav")).unwrap();
        assert_eq!(writes.move_away(&root.join("a.wav"), "replaced").unwrap(), root.join("replaced/a.wav"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A link to a file elsewhere gives way itself; the file stays as it is.
    #[cfg(unix)]
    #[test]
    fn a_link_is_replaced_and_not_what_it_leads_to() {
        let dir = tempdir("writes-link");
        let root = dir.join("media");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.join("mine.wav"), b"mine").unwrap();
        let writes = Writes::new(root.clone());
        let link = |name: &str| std::os::unix::fs::symlink(dir.join("mine.wav"), root.join(name)).unwrap();
        link("a.wav");
        writes.open_way(&root.join("a.wav")).unwrap();
        assert!(!root.join("a.wav").exists());
        link("b.wav");
        writes.move_away(&root.join("b.wav"), "replaced").unwrap();
        assert_eq!(std::fs::read(dir.join("mine.wav")).unwrap(), b"mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
