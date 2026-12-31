//! Files taken into the show: checked, stored relative to the media folder or copied into it in the background.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use jq_core::Notice;
use jq_core::error::{AppError, Error};
use jq_show::paths::{self, FileState, NameCheck, real_or_given, real_path};

use super::Session;
use super::bringing::{Bringing, Picked};

/// How picked files are stored.
#[derive(Debug, Default)]
pub struct Import {
    /// Copy files outside the media folder into it; otherwise they are
    /// linked by their absolute path.
    pub copy_outside: bool,
    /// For copied files whose name is taken by a different file, by picked
    /// path (see `check_import`). Without a choice the copy is renamed.
    pub on_clash: HashMap<PathBuf, OnClash>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnClash {
    /// Copy under the next free name (`donner-2.wav`).
    Rename,
    /// Link to the file that already has the name; nothing is copied.
    UseExisting,
    /// Leave the file out.
    Skip,
}

/// Files of a pick that need a question before they are added.
#[derive(Debug, Default)]
pub struct ImportCheck {
    /// Picked paths outside the media folder.
    pub outside: Vec<PathBuf>,
    /// Of those, the ones whose name is taken when copied in.
    pub clashes: Vec<ImportClash>,
    /// Of those, the ones whose name holds the same file already (in the
    /// media folder or picked before); send them as `UseExisting`.
    pub identical: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct ImportClash {
    pub path: PathBuf,
    /// Stored path of the file that has the name.
    pub existing: String,
    /// Taken by an earlier file of the same pick (`UseExisting` makes no
    /// sense then), not by one in the media folder.
    pub picked: bool,
}

/// Which of `paths` lie outside `media_dir` and which of those clash when
/// copied in. Reads whole files to compare them, so it must not run on the
/// show thread.
pub fn check_import(media_dir: &Path, paths: &[PathBuf]) -> Result<ImportCheck, Error> {
    let media_canonical = real_or_given(media_dir);
    let mut check = ImportCheck::default();
    let mut canonical = Vec::new();
    for path in paths {
        let c = real_path(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if paths::relativize(&media_canonical, &c).is_none() {
            check.outside.push(path.clone());
            canonical.push(c);
        }
    }
    let names = paths::name_clashes(media_dir, &canonical).map_err(|e| Error::from(e.to_string()))?;
    for (path, name) in check.outside.iter().zip(names) {
        match name {
            NameCheck::Free => {}
            NameCheck::Identical => check.identical.push(path.clone()),
            NameCheck::Clash(c) => {
                check.clashes.push(ImportClash { path: path.clone(), existing: c.existing, picked: c.picked })
            }
        }
    }
    Ok(check)
}

impl Session {
    /// Takes the copies done meanwhile: their files are read and armed like
    /// any other. Returns true if any finished.
    pub(super) fn collect_copies(&mut self, notices: &mut Vec<Notice>) -> bool {
        let done = self.copier.poll();
        if done.is_empty() {
            return false;
        }
        for (target, result) in done {
            let Some(i) = self.copies.iter().position(|c| c.target == target) else { continue };
            let copy = self.copies.remove(i);
            let stamp = match result {
                Ok(stamp) => stamp,
                Err(e) => {
                    notices.push(Notice::NotCopied { file: copy.stored, error: e });
                    continue;
                }
            };
            // Known as it is now, so the watcher reports no change, also not
            // with a look from before.
            if let Some(file) = self.media.get_mut(&copy.stored) {
                let version = file.reread(stamp);
                file.since = Some(Instant::now());
                self.prober.request(&copy.stored, target.clone(), version);
            }
            self.states.insert(copy.stored, FileState::Found);
            // It was not there yet when show mode began.
            if self.settings.show_mode {
                self.lock_files([target], notices);
            }
        }
        self.find_issues();
        self.watcher.rescan();
        self.media_news += 1;
        self.runner.set_importing(self.importing_paths());
        true
    }

    /// Queues the copies the last edit planned.
    pub(super) fn start_copies(&mut self) {
        for (from, to, stored) in self.planned.drain(..) {
            self.copies.push(self.copier.copy(from, to, stored));
        }
        self.media_news += 1;
        self.runner.set_importing(self.importing_paths());
    }

    pub fn importing_paths(&self) -> HashSet<PathBuf> {
        self.copies.iter().map(|c| c.target.clone()).collect()
    }

    /// Files being copied into the media folder, for the state event.
    pub fn imports(&self) -> Vec<ImportState> {
        let brought = self.bringing.iter().flat_map(Bringing::files);
        self.copies
            .iter()
            .chain(brought)
            .map(|c| ImportState { file: c.stored.clone(), progress: c.progress() })
            .collect()
    }

    /// Turns a picked file into a stored path. A file outside the media
    /// folder that is to be copied gets its name there right away; the copy
    /// is planned (see `start_copies`). Never reads a file. `None`: skipped.
    pub(super) fn store_media(
        &mut self,
        path: &Path,
        import: &Import,
        notices: &mut Vec<Notice>,
    ) -> Result<Option<String>, Error> {
        let media = self.file.media_dir();
        let canonical = real_path(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let media_canonical = real_or_given(&media);
        if let Some(rel) = paths::relativize(&media_canonical, &canonical) {
            return Ok(Some(rel));
        }
        if !import.copy_outside {
            notices.push(Notice::OutsideShowFolder { path: path.display().to_string() });
            let stored = stored_outside(&canonical);
            match &mut self.picks {
                Some(picks) => picks.add(Picked { stored: stored.clone(), copy: None }),
                None => self.is_picked(&stored),
            }
            return Ok(Some(stored));
        }
        let choice = import.on_clash.get(path).copied();
        if choice == Some(OnClash::Skip) {
            return Ok(None);
        }
        if let Some(picks) = &mut self.picks {
            // Played from where it is until the show gets it.
            let name =
                canonical.file_name().and_then(|name| name.to_str()).ok_or(AppError::InvalidFileName)?;
            if choice == Some(OnClash::UseExisting) && media.join(name).is_file() {
                return Ok(Some(name.to_owned()));
            }
            let stored = stored_outside(&canonical);
            picks.add(Picked { stored: stored.clone(), copy: Some(choice) });
            return Ok(Some(stored));
        }
        self.copy_in(canonical, choice, notices).map(Some)
    }

    /// Gives the file `canonical`, which is outside the media folder, its name there and plans the copy (see
    /// `start_copies`); `choice` is what is to be done if the name is taken.
    pub(super) fn copy_in(
        &mut self,
        canonical: PathBuf,
        choice: Option<OnClash>,
        notices: &mut Vec<Notice>,
    ) -> Result<String, Error> {
        let media = self.file.media_dir();
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::from(AppError::InvalidFileName))?;
        // Names of copies under way or planned are taken, too.
        // (Also in other capitals, which are the same file on Windows and macOS.)
        let taken = |n: &str| {
            let is = |stored: &str| stored.to_lowercase() == n.to_lowercase();
            self.copies.iter().any(|c| is(&c.stored))
                || self.planned.iter().any(|(_, _, s)| is(s))
                || self.bringing.iter().flat_map(Bringing::files).any(|copy| is(&copy.stored))
        };
        if choice == Some(OnClash::UseExisting) && (media.join(name).is_file() || taken(name)) {
            return Ok(name.to_owned());
        }
        let stored = paths::free_name(&media, name, taken);
        // A rename the operator chose needs no warning.
        if stored != name && choice != Some(OnClash::Rename) {
            notices.push(Notice::NameTaken { name: name.to_string(), stored: stored.clone() });
        }
        self.planned.push((canonical, self.file.media_place().resolve(&stored), stored.clone()));
        Ok(stored)
    }

    /// `store_media` for every path, leaving out skipped ones.
    pub(super) fn store_all(
        &mut self,
        paths: &[PathBuf],
        import: &Import,
        notices: &mut Vec<Notice>,
    ) -> Result<Vec<String>, Error> {
        let mut files = Vec::new();
        for path in paths {
            files.extend(self.store_media(path, import, notices)?);
        }
        Ok(files)
    }
}

/// How a file outside the media folder is stored.
fn stored_outside(canonical: &Path) -> String {
    canonical.to_string_lossy().replace('\\', "/")
}

/// The existing media folder `dir` as a show file in `show_dir` (a real path)
/// stores it.
pub(crate) fn stored_media_root(show_dir: &Path, dir: &Path) -> Result<String, Error> {
    let dir =
        real_path(dir).map_err(|e| Error::from(AppError::MediaDirUnreachable { error: e.to_string() }))?;
    if !dir.is_dir() {
        return Err(AppError::NotAFolder { path: dir.display().to_string() }.into());
    }
    paths::media_root(show_dir, &dir)
        .ok_or_else(|| AppError::MediaDirNotStorable { path: dir.display().to_string() }.into())
}

/// A file being copied into the media folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportState {
    /// Stored path, as the cues use it.
    pub file: String,
    /// 0…1; 0 while waiting for the copies before it.
    pub progress: f32,
}
