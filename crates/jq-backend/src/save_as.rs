//! Saving the show under a new name, in a new show folder or directly in a
//! chosen one. Its media are either copies of the files the show uses or the
//! old media folder, linked. Copying happens off the show thread, in whatever
//! thread calls [`save_as`] (a frontend's blocking task).

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use jq_core::{Notice, SaveAsOptions};
use jq_show::ShowFile;
use jq_show::paths;

use crate::backend::Request;
use crate::channel::{Backend, REPLY_TIMEOUT};
use crate::error::{AppError, Error};
use crate::session::real_path;

/// A place ready for the show to go on in
/// ([`Session::save_as`](crate::session::Session::save_as)).
#[derive(Debug)]
pub struct Prepared {
    /// The new show file, not written yet.
    pub path: PathBuf,
    /// Its media folder as stored.
    pub media_root: String,
    /// The folder made for it, removed again if saving fails: the show folder,
    /// or the media folder in a folder that was there before.
    pub created: Option<PathBuf>,
    /// The stored paths whose files were to be copied (`None`: linked).
    pub copied: Option<Vec<String>>,
    /// For the operator, once it worked.
    pub warnings: Vec<Notice>,
}

impl Prepared {
    /// Removes what was made for the new show.
    pub fn undo(&self) {
        if let Some(created) = &self.created {
            let _ = std::fs::remove_dir_all(created);
        }
    }
}

/// Saves the show as `<dir>/<name>/<name>.jqshow` or `<dir>/<name>.jqshow`
/// (`options`) and goes on there; the answer is the show thread's (the
/// revision). Fails in show mode, while cues run or files are being copied in.
/// Blocks until done (copying may take long), so never on a UI thread or an
/// async runtime's own threads.
pub fn save_as(
    backend: &Backend,
    dir: &Path,
    name: &str,
    options: SaveAsOptions,
) -> Result<serde_json::Value, Error> {
    let (tx, rx) = mpsc::channel();
    backend.send(Request::SaveAsPlan(tx))?;
    let (media_dir, files) = rx.recv_timeout(REPLY_TIMEOUT).map_err(|_| Error::from(AppError::NoReply))??;
    let prepared = prepare(dir, name, &media_dir, files, options)?;
    // From here on the show thread undoes it if it fails.
    backend.ask_blocking(|reply| Request::SaveAs { prepared, options, reply }, REPLY_TIMEOUT)
}

/// Finds the new show's place, creating its folder if wanted, and fills its
/// media folder with `files`. On failure nothing is left behind.
fn prepare(
    dir: &Path,
    name: &str,
    media_dir: &Path,
    files: Vec<String>,
    options: SaveAsOptions,
) -> Result<Prepared, Error> {
    let path =
        if options.create_folder { ShowFile::create_folder(dir, name) } else { ShowFile::path_in(dir, name) }
            .map_err(Error::from)?;
    let folder = path.parent().expect("show file lies in a folder").to_owned();
    let mut prepared = Prepared {
        path,
        media_root: "media".into(),
        created: options.create_folder.then(|| folder.clone()),
        copied: None,
        warnings: Vec::new(),
    };
    if !options.copy_media {
        prepared.media_root = linked_root(&folder, media_dir);
        return Ok(prepared);
    }
    let media = folder.join("media");
    if let Err(e) = std::fs::create_dir(&media) {
        prepared.undo();
        let path = media.display().to_string();
        return Err(match e.kind() {
            std::io::ErrorKind::AlreadyExists => jq_show::ShowError::Exists { path }.into(),
            _ => format!("{path}: {e}").into(),
        });
    }
    prepared.created.get_or_insert_with(|| media.clone());
    match copy(media_dir, &media, &files) {
        Ok(warnings) => prepared.warnings = warnings,
        Err(e) => {
            prepared.undo();
            return Err(e);
        }
    }
    // The show thread checks that nothing it uses then was left out.
    prepared.copied = Some(files);
    Ok(prepared)
}

/// Copies `files` into the empty folder `to`; what was not copied is a warning.
fn copy(from: &Path, to: &Path, files: &[String]) -> Result<Vec<Notice>, Error> {
    let copied = paths::copy_media(from, to, files.iter().map(String::as_str))
        .map_err(|e| Error::from(AppError::MediaNotCopied { error: e }))?;
    let mut warnings = Vec::new();
    if !copied.missing.is_empty() {
        warnings.push(Notice::SaveAsMissing { count: copied.missing.len(), file: copied.missing[0].clone() });
    }
    if !copied.outside.is_empty() {
        warnings.push(Notice::SaveAsOutside { count: copied.outside.len(), file: copied.outside[0].clone() });
    }
    Ok(warnings)
}

/// The media folder relative to the new show file's folder when it is inside
/// it; otherwise its absolute path.
fn linked_root(folder: &Path, media_dir: &Path) -> String {
    let real = |p: &Path| real_path(p).unwrap_or_else(|_| p.to_path_buf());
    paths::media_root(&real(folder), &real(media_dir))
        .unwrap_or_else(|| media_dir.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: SaveAsOptions = SaveAsOptions { create_folder: true, copy_media: false };
    const COPY: SaveAsOptions = SaveAsOptions { create_folder: true, copy_media: true };

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-backend-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `dir` with the show folder "Alt" and its media folder, holding one of the two files used.
    fn old_show(dir: &Path) -> (PathBuf, Vec<String>) {
        let media = dir.join("Alt/media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("a.wav"), b"a").unwrap();
        (media, vec!["a.wav".to_string(), "weg.wav".to_string()])
    }

    #[test]
    fn links_or_copies_the_media() {
        let dir = tempdir("save-as");
        let (media, files) = old_show(&dir);

        let linked = prepare(&dir, "Verknüpft", &media, files.clone(), LINK).unwrap();
        assert_eq!(linked.path, dir.join("Verknüpft/Verknüpft.jqshow"));
        let media_root = real_path(&media).unwrap().to_str().unwrap().replace('\\', "/");
        assert_eq!((linked.media_root.as_str(), linked.warnings.len()), (media_root.as_str(), 0));
        assert!(linked.copied.is_none() && !dir.join("Verknüpft/media").exists());
        assert!(paths::resolve(linked.path.parent().unwrap(), &linked.media_root).join("a.wav").is_file());

        let copied = prepare(&dir, "Kopie", &media, files.clone(), COPY).unwrap();
        assert_eq!((copied.media_root.as_str(), &copied.copied), ("media", &Some(files.clone())));
        assert!(
            matches!(&copied.warnings[0], Notice::SaveAsMissing { file, .. } if file == "weg.wav"),
            "{:?}",
            copied.warnings
        );
        assert_eq!(std::fs::read(copied.path.with_file_name("media").join("a.wav")).unwrap(), b"a");

        assert!(matches!(
            prepare(&dir, "Kopie", &media, files, COPY),
            Err(Error::Show(jq_show::ShowError::Exists { .. }))
        ));
        assert!(copied.path.with_file_name("media").is_dir(), "the folder there before stays");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_directly_in_the_chosen_folder() {
        let dir = tempdir("save-as-direct");
        let (media, files) = old_show(&dir);
        let direct = |options| SaveAsOptions { create_folder: false, ..options };

        // Next to the old show file its media folder stays relative.
        let linked = prepare(&dir.join("Alt"), "Neu", &media, files.clone(), direct(LINK)).unwrap();
        assert_eq!((linked.path.clone(), linked.media_root.as_str()), (dir.join("Alt/Neu.jqshow"), "media"));
        linked.undo();
        assert!(media.join("a.wav").is_file(), "nothing was made, nothing goes");

        // A media folder already there is not mixed with the copies, nor removed.
        let taken = prepare(&dir.join("Alt"), "Neu", &media, files.clone(), direct(COPY));
        assert!(matches!(taken, Err(Error::Show(jq_show::ShowError::Exists { .. }))));
        assert!(media.join("a.wav").is_file());

        let target = dir.join("Ziel");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("notes.txt"), b"x").unwrap();
        let copied = prepare(&target, "Neu", &media, files, direct(COPY)).unwrap();
        assert_eq!(copied.path, target.join("Neu.jqshow"));
        assert!(target.join("media/a.wav").is_file());
        copied.undo();
        assert!(!target.join("media").exists() && target.join("notes.txt").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
