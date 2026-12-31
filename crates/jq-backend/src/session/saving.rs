//! Saving the show, saving it as another one and the autosave; the writing is done in the background.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use jq_core::error::{AppError, Error};
use jq_core::{Notice, SaveAsOptions};
use jq_show::{Cue, MediaPlace, Show, ShowFile, paths};

use super::Session;
use super::checks::*;
use super::media::media_in;
use super::redundancy::next_serial;
use crate::backend::{Reply, Request};
use crate::save_as::Prepared;
use crate::writer::Key;

/// Quiet time after the last edit before the autosave is written.
pub(super) const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);

/// A save under way on the writer thread.
pub(super) struct Saving {
    /// Whether the show was written.
    result: Receiver<Result<(), Error>>,
    /// The show as given to the writer, and the editor revision it has.
    file: ShowFile,
    revision: u64,
    /// `Session::autosaved` before.
    autosaved: u64,
    reply: Reply,
    /// The show goes on in `file`, made as the options say.
    save_as: Option<(Prepared, SaveAsOptions)>,
}

impl Session {
    /// Saves the show as it is now, in the background: nothing here waits for
    /// the disk. It runs on the writer thread, after an autosave still
    /// queued, so that one cannot land after the autosave is removed here.
    /// `reply` gets a failure as soon as it happens and "saved" once
    /// [`Self::collect_saves`] has taken the result. `over`: also over what
    /// somebody else has made of the file since it was opened or saved.
    pub fn save(&mut self, over: bool, reply: Reply) {
        let mut file = self.file.clone();
        file.show = self.editor.show().clone();
        self.write_show(file, over, reply, None);
        // The save takes care of the autosave.
        self.autosaved = self.editor.revision();
    }

    /// Saves the show as [`Self::save`] does, but into the file `path` in its folder; once that is done it goes on there,
    /// and its file so far stays as it is.
    pub fn save_copy(&mut self, path: PathBuf, reply: Reply) {
        let mut file = ShowFile::new(path, self.editor.show().clone());
        file.media_at = self.file.media_at.clone();
        self.write_show(file, false, reply, None);
        self.autosaved = self.editor.revision();
    }

    /// Queues writing `file` (the show as it is now).
    fn write_show(
        &mut self,
        file: ShowFile,
        over: bool,
        reply: Reply,
        save_as: Option<(Prepared, SaveAsOptions)>,
    ) {
        let (tx, result) = mpsc::channel();
        let remove_autosave = self.recovery.is_none() && save_as.is_none();
        let prepared = save_as.as_ref().map(|(prepared, _)| prepared.clone());
        let (written, answer, done) = (file.clone(), reply.clone(), self.midi_tx.clone());
        self.writer.submit(None, move || {
            let saved = if over { written.save_over() } else { written.save() }.map_err(Error::from);
            let removed = match (&saved, remove_autosave) {
                (Ok(()), true) => written.remove_autosave().map_err(Error::from),
                _ => Ok(()),
            };
            if let (Err(_), Some(prepared)) = (&saved, &prepared) {
                prepared.undo();
            }
            // Told from here, so a failure arrives even if the session has ended.
            let failure = saved.as_ref().err().or(removed.as_ref().err()).cloned();
            let failed = failure.is_some();
            if let Some(error) = failure {
                let _ = answer.send(Err(error));
            }
            if tx.send(saved).is_err() && !failed {
                let _ = answer.send(Ok(0));
            }
            let _ = done.send(Request::SaveDone);
            Ok(())
        });
        self.saving.push_back(Saving {
            result,
            file,
            revision: self.editor.revision(),
            autosaved: self.autosaved,
            reply,
            save_as,
        });
    }

    /// A save is under way.
    pub fn is_saving(&self) -> bool {
        !self.saving.is_empty()
    }

    /// "Save as" or saving a copy is under way: where the next save goes is not settled yet.
    pub fn is_moving(&self) -> bool {
        self.saving.iter().any(|saving| saving.file.path != self.file.path)
    }

    /// Takes the saves done meanwhile: what was written is the saved show
    /// now, whatever was edited since stays unsaved. Returns whom to tell
    /// that it worked, or why going on in the new place did not; a failed
    /// write has been told already.
    pub fn collect_saves(&mut self, notices: &mut Vec<Notice>) -> Vec<(Reply, Result<(), Error>)> {
        let mut done = Vec::new();
        while let Some(first) = self.saving.front() {
            let result = match first.result.try_recv() {
                Ok(result) => result.map_err(|_| None),
                Err(TryRecvError::Empty) => break,
                // Its job panicked, so it told nobody.
                Err(TryRecvError::Disconnected) => Err(Some(AppError::WriterPanicked.into())),
            };
            let Some(Saving { file, revision, autosaved, reply, save_as, .. }) = self.saving.pop_front()
            else {
                break;
            };
            let result = match (result, save_as) {
                (Ok(()), None) => {
                    self.editor.mark_saved(file.show.clone());
                    let moved = file.path != self.file.path;
                    if moved && self.recovery.is_none() {
                        // Its changes are in the new file.
                        self.remove_autosave(None);
                    }
                    let media_at = self.file.media_at.take();
                    self.file = file;
                    self.file.media_at = media_at;
                    if moved {
                        self.remember_path();
                        let file = self.file.path.file_name().unwrap_or_default().to_string_lossy().into();
                        notices.push(Notice::ShowCopied { file });
                    }
                    // Where the files are now, also if that has changed since.
                    self.file.show.media_root = self.editor.show().media_root.clone();
                    self.file.converted = None;
                    Ok(())
                }
                (Ok(()), Some((prepared, options))) => {
                    self.go_on_as(file, revision, prepared, options, notices)
                }
                (Err(error), save_as) => {
                    // The autosave is as it was before, and due again.
                    if save_as.is_none() && self.autosaved == revision {
                        self.autosaved = autosaved;
                    }
                    let Some(error) = error else { continue };
                    Err(error)
                }
            };
            self.saves += 1;
            done.push((reply, result));
        }
        done
    }

    /// The show file without its show, for removing its autosave.
    fn autosave_target(&self) -> (Option<Key>, ShowFile) {
        let key = Key::new(self.file.autosave_path(), "autosave");
        (Some(key), ShowFile::new(self.file.path.clone(), Show::default()))
    }

    /// Removes the autosave on the writer thread, after a write of it still
    /// queued; a failure goes to `reply`, or is a notice without one.
    fn remove_autosave(&self, reply: Option<Reply<()>>) {
        let (_, file) = self.autosave_target();
        self.writer.submit(None, move || {
            let removed = file.remove_autosave();
            match reply {
                Some(reply) => {
                    let _ = reply.send(removed.map_err(Error::from));
                    Ok(())
                }
                None => removed.map_err(|e| Notice::AutosaveNotDeleted { error: e.to_string().into() }),
            }
        });
    }

    /// Writes the autosave once edits have been quiet for a moment. Edits are
    /// locked in show mode, so this never writes during a performance.
    pub fn autosave_tick(&mut self, now: Instant) {
        let revision = self.editor.revision();
        if revision == self.autosaved || self.recovery.is_some() {
            return;
        }
        if revision != self.seen.0 {
            self.seen = (revision, now);
            return;
        }
        if now.duration_since(self.seen.1) < AUTOSAVE_DELAY {
            return;
        }
        self.autosaved = revision;
        // Queued: the show thread never waits for the disk here. A failure
        // comes back as a notice from the writer.
        let (key, mut file) = self.autosave_target();
        let write = self.editor.is_dirty();
        if write {
            file.show = self.editor.show().clone();
        }
        self.writer.submit(key, move || {
            let result = if write { file.write_autosave(&file.show) } else { file.remove_autosave() };
            result.map_err(|e| Notice::AutosaveFailed { error: e.to_string().into() })
        });
    }

    /// Restores (one undo step) or discards the autosave found on opening.
    /// Allowed in show mode too: it is a deliberate decision after a crash.
    pub fn recover(&mut self, apply: bool, notices: &mut Vec<Notice>) {
        let Some((mut show, _)) = self.recovery.take() else { return };
        if apply {
            limits_in_range(&mut show, notices);
            self.editor.change(|s| *s = show);
            self.show_changed();
            self.update_lock(notices);
            self.enforce_show_mode_lock(notices);
        } else {
            self.remove_autosave(None);
        }
    }

    /// The operator left without saving: the autosave is no longer wanted.
    /// An undecided recovery is kept for the next opening. `reply` is
    /// answered once it is gone.
    pub fn discard_autosave(&self, reply: Option<Reply<()>>) {
        if self.recovery.is_none() {
            self.remove_autosave(reply);
        } else if let Some(reply) = reply {
            let _ = reply.send(Ok(()));
        }
    }

    /// Changes the display name; refused in show mode.
    pub fn rename(&mut self, name: &str) -> Result<(), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::NameEmpty.into());
        }
        if self.editor.show().name != name {
            self.editor.change(|show| show.name = name.to_owned());
        }
        Ok(())
    }

    /// The media folder and every stored path the show may need after
    /// saving it elsewhere: in its undo history too, and on the clipboard.
    /// Refused where renaming is.
    pub fn save_as_plan(&self) -> Result<(MediaPlace, Vec<String>), Error> {
        self.check_save_as()?;
        Ok((self.file.media_place(), self.media_to_keep()))
    }

    /// The stored paths of all files that the show may need elsewhere. Those picked for the working copy from outside the
    /// media folder are none yet.
    fn media_to_keep(&self) -> Vec<String> {
        let mut files = media_in(self.editor.history(), &self.clipboard);
        let picked = media_in(std::iter::empty(), &self.cues_apart()).into_iter();
        files.extend(picked.filter(|file| jq_show::is_inside(file)));
        files.sort();
        files.dedup();
        files
    }

    fn check_save_as(&self) -> Result<(), Error> {
        self.check_media_at_rest(AppError::SaveAsBusyCue, AppError::SaveAsBusyFiles)
    }

    /// Refuses what moves the show or its media folder: in show mode, while a cue runs (`cue`), while files are copied
    /// or searched (`files`), and before it is decided what becomes of a recovered version.
    pub(super) fn check_media_at_rest(&self, cue: AppError, files: AppError) -> Result<(), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        if !self.runner.is_idle() {
            return Err(cue.into());
        }
        if !self.copies.is_empty() || self.is_bringing() || self.search.is_some() {
            return Err(files.into());
        }
        if self.recovery.is_some() {
            return Err(AppError::DecideRecovery.into());
        }
        Ok(())
    }

    /// Saves the show in the place `prepared` for it (media already copied if
    /// wanted), as a show of its own with a new id, in the background like
    /// [`Self::save`]; once that is done [`Self::collect_saves`] goes on
    /// there. Refused if files were copied and the show has started using
    /// another one meanwhile (the new media folder would lack it). On failure
    /// what was prepared is removed again.
    pub fn save_as(&mut self, prepared: Prepared, options: SaveAsOptions, reply: Reply) {
        if let Err(e) = self.check_prepared(&prepared) {
            self.writer.submit(None, move || {
                prepared.undo();
                let _ = reply.send(Err(e));
                Ok(())
            });
            return;
        }
        let path = prepared.path.clone();
        let name = paths::title_of(&path);
        let (id, media_root) = (uuid::Uuid::new_v4(), prepared.media_root.clone());
        let mut show = Show { id, name, media_root, ..self.editor.show().clone() };
        let place = self.file.media_place();
        show.change_roots(|cue| bring_inside(cue, &place));
        let file = ShowFile::new(path, show);
        self.write_show(file, false, reply, Some((prepared, options)));
    }

    /// Whether the show can go on in the place `prepared` for it.
    fn check_prepared(&self, prepared: &Prepared) -> Result<(), Error> {
        self.check_save_as()?;
        if let Some(copied) = &prepared.copied {
            let copied: HashSet<&String> = copied.iter().collect();
            if self.media_to_keep().iter().any(|f| !copied.contains(f)) {
                return Err(AppError::SaveAsChanged.into());
            }
        }
        Ok(())
    }

    /// Goes on as the show written to `file` from the show at `revision`.
    /// This machine's settings for the old one (routing, OSC
    /// addresses) are copied under its id. The old show stays as last saved;
    /// its autosave goes, its changes are in the new show or still unsaved
    /// there. If the show cannot go on there any more (a cue was started
    /// while it was written), the new show is removed again.
    fn go_on_as(
        &mut self,
        file: ShowFile,
        revision: u64,
        mut prepared: Prepared,
        options: SaveAsOptions,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        if let Err(e) = self.check_prepared(&prepared) {
            self.writer.submit(None, move || {
                let _ = std::fs::remove_file(&file.path);
                prepared.undo();
                Ok(())
            });
            return Err(e);
        }
        // Lost, the old autosave would only offer changes saved here. Queued
        // after a write of it that may still be waiting.
        let (key, old) = self.autosave_target();
        self.writer.submit(key, move || {
            let _ = old.remove_autosave();
            Ok(())
        });
        let place = self.file.media_place();
        self.clipboard.iter_mut().for_each(|cue| bring_inside(cue, &place));
        self.file = file;
        self.is_copy = false;
        // Another show to whoever goes by it.
        self.serial = next_serial();
        let (id, show_name) = (self.file.show.id, self.file.show.name.clone());
        let media_root = self.file.show.media_root.clone();
        self.editor.change_history(|s| {
            s.id = id;
            s.name = show_name.clone();
            s.media_root = media_root.clone();
            s.change_roots(|cue| bring_inside(cue, &place));
        });
        self.bring_working_inside(&place);
        self.save_settings();
        self.editor.mark_saved(self.file.show.clone());
        // What was edited since gets an autosave next to the new file.
        self.autosaved = revision;
        // It goes on as the same show, under its new id.
        self.runner.set_show(self.editor.show().clone());
        self.media_dir_changed();
        self.refresh_media(false);
        self.remember_path();
        self.remember_save_as(options);
        notices.append(&mut prepared.warnings);
        Ok(())
    }
}

/// Has the sound and playlist cues in `cue`, also own ones of triggers, find the files that `place` keeps apart by where they are in the media folder.
pub(super) fn bring_inside(cue: &mut Cue, place: &MediaPlace) {
    if place.outside.is_none() {
        return;
    }
    cue.visit_mut(&mut |cue| {
        // (A group's files are those of the cues in it.)
        let files = if cue.is_group() { Vec::new() } else { cue.media_files_mut() };
        for file in files {
            if let Some(inside) = place.inside(file) {
                *file = inside;
            }
        }
    });
}
