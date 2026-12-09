//! Tidying the media folder: the files in it that no cue uses, and deleting them for good. The file-system work
//! happens in whatever thread calls these (a frontend's blocking task), never on the show thread.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use jq_show::paths;
use serde::Serialize;

use crate::backend::Request;
use crate::channel::{Backend, REPLY_TIMEOUT};
use crate::error::{AppError, Error};

/// A file in the media folder that no cue uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnusedFile {
    /// Stored path, relative to the media folder, `/`-separated.
    pub file: String,
    pub bytes: u64,
}

/// What [`clean_media`] did.
#[derive(Clone, Debug, Serialize)]
pub struct Cleaned {
    pub deleted: usize,
    /// Files that could not be deleted, with the reason.
    pub failed: Vec<jq_i18n::Detail>,
}

/// The media folder and the stored paths the show may still need.
fn used_media(backend: &Backend) -> Result<(PathBuf, Vec<String>), Error> {
    let (tx, rx) = mpsc::channel();
    backend.send(Request::UsedMedia(tx))?;
    rx.recv_timeout(REPLY_TIMEOUT).map_err(|_| Error::from(AppError::NoReply))?
}

fn unused(media_dir: &Path, used: &[String]) -> Vec<(String, u64)> {
    paths::unused_media(media_dir, used.iter().map(String::as_str))
}

/// Files in the media folder that neither the show (as edited or as saved) nor the clipboard uses. Fails in show
/// mode. Blocks while the folder is read.
pub fn unused_media(backend: &Backend) -> Result<Vec<UnusedFile>, Error> {
    let (media_dir, used) = used_media(backend)?;
    Ok(unused(&media_dir, &used).into_iter().map(|(file, bytes)| UnusedFile { file, bytes }).collect())
}

/// Deletes `files` (from [`unused_media`]) for good, leaving out those the show has started using meanwhile, and the
/// folders left empty. Blocks while it deletes.
pub fn clean_media(backend: &Backend, files: Vec<String>) -> Result<Cleaned, Error> {
    let (media_dir, used) = used_media(backend)?;
    let unused: HashSet<String> = unused(&media_dir, &used).into_iter().map(|(file, _)| file).collect();
    let files: Vec<String> = files.into_iter().filter(|f| unused.contains(f)).collect();
    let failed = paths::remove_media(&media_dir, &files);
    Ok(Cleaned {
        deleted: files.len() - failed.len(),
        failed: failed.into_iter().map(|(file, e)| paths::file_detail(file, e)).collect(),
    })
}
