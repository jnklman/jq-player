//! Tidying the media folder: the files in it that no cue uses, and deleting them for good. The file-system work
//! happens in whatever thread calls these (a frontend's blocking task), never on the show thread.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use jq_core::error::{AppError, Error};
use jq_show::paths;

use crate::backend::Request;
use crate::channel::{Backend, REPLY_TIMEOUT};
use crate::session::UsedMedia;
use jq_show::paths::real_path;

/// A file in the media folder that no cue uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnusedFile {
    /// Stored path, relative to the media folder, `/`-separated.
    pub file: String,
    pub bytes: u64,
}

/// What [`unused_media`] found.
#[derive(Clone, Debug)]
pub struct Unused {
    pub files: Vec<UnusedFile>,
    /// Other shows may use the media folder too, and some of `files` with it.
    pub shared: bool,
}

/// What [`clean_media`] did.
#[derive(Clone, Debug)]
pub struct Cleaned {
    pub deleted: usize,
    /// Files that could not be deleted, with the reason.
    pub failed: Vec<jq_i18n::Detail>,
}

/// The media folder and the stored paths the show may still need. Refused for a media folder holding the show file.
fn used_media(backend: &Backend) -> Result<UsedMedia, Error> {
    let (tx, rx) = mpsc::channel();
    backend.send(Request::UsedMedia(tx))?;
    let used = rx.recv_timeout(REPLY_TIMEOUT).map_err(|_| Error::from(AppError::NoReply))??;
    if real(show_dir(&used.show_file)).starts_with(real(&used.media_dir)) {
        return Err(AppError::MediaDirHasShow.into());
    }
    Ok(used)
}

fn real(path: &Path) -> PathBuf {
    real_path(path).unwrap_or_else(|_| path.to_path_buf())
}

fn show_dir(show_file: &Path) -> &Path {
    show_file.parent().unwrap_or(Path::new("."))
}

fn unused(media_dir: &Path, used: &[String]) -> Vec<(String, u64)> {
    paths::unused_media(media_dir, used.iter().map(String::as_str))
}

/// Files in the media folder that neither the show (as edited or as saved) nor the clipboard uses. Fails in show
/// mode. Blocks while the folder is read.
pub fn unused_media(backend: &Backend) -> Result<Unused, Error> {
    let UsedMedia { media_dir, show_file, files } = used_media(backend)?;
    Ok(Unused {
        files: unused(&media_dir, &files)
            .into_iter()
            .map(|(file, bytes)| UnusedFile { file, bytes })
            .collect(),
        shared: may_be_shared(&media_dir, &show_file),
    })
}

/// Whether shows other than `show_file` may use `media_dir`: it lies outside the show's folder, or another show file is
/// in that folder.
fn may_be_shared(media_dir: &Path, show_file: &Path) -> bool {
    let show_dir = show_dir(show_file);
    if !real(media_dir).starts_with(real(show_dir)) {
        return true;
    }
    std::fs::read_dir(show_dir).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|e| e.eq_ignore_ascii_case(jq_show::SHOW_FILE_EXTENSION))
            && path.file_name() != show_file.file_name()
    })
}

/// Deletes `files` (from [`unused_media`]) for good, leaving out those the show has started using meanwhile, and the
/// folders left empty. Blocks while it deletes.
pub fn clean_media(backend: &Backend, files: Vec<String>) -> Result<Cleaned, Error> {
    let UsedMedia { media_dir, files: used, .. } = used_media(backend)?;
    let unused: HashSet<String> = unused(&media_dir, &used).into_iter().map(|(file, _)| file).collect();
    let files: Vec<String> = files.into_iter().filter(|f| unused.contains(f)).collect();
    let failed = paths::remove_media(&media_dir, &files);
    Ok(Cleaned {
        deleted: files.len() - failed.len(),
        failed: failed.into_iter().map(|(file, e)| paths::file_detail(file, e)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_media_folder_other_shows_may_use_is_told() {
        let dir = std::env::temp_dir().join(format!("jq-clean-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let show = dir.join("One/One.jqshow");
        for folder in ["One/media", "sounds"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        std::fs::write(&show, "{}").unwrap();
        std::fs::write(dir.join("One/One.jqshow.autosave"), "{}").unwrap();
        // A media folder holding the show file is refused, with whatever else is in it.
        let refuses = |media_dir: PathBuf| {
            let (tx, rx) = mpsc::channel();
            let backend = Backend::new(tx);
            let show_file = show.clone();
            let answer = std::thread::spawn(move || {
                let Ok(Request::UsedMedia(reply)) = rx.recv() else { panic!() };
                reply.send(Ok(UsedMedia { media_dir, show_file, files: Vec::new() })).unwrap();
            });
            let result = unused_media(&backend);
            answer.join().unwrap();
            matches!(result, Err(Error::App(AppError::MediaDirHasShow)))
        };
        assert!(refuses(dir.clone()) && refuses(dir.join("One")) && !refuses(dir.join("One/media")));

        assert!(!may_be_shared(&dir.join("One/media"), &show), "the show's own");
        assert!(may_be_shared(&dir.join("sounds"), &show), "outside the show's folder");
        std::fs::write(dir.join("One/Two.jqshow"), "{}").unwrap();
        assert!(may_be_shared(&dir.join("One/media"), &show), "another show next to it");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
