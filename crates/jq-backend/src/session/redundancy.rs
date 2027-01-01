//! A show that is open on two computers: what the backup's session takes from the primary's, and what is asked of either.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use jq_audio::ToneOut;
use jq_core::command::{self, Command, Plan};
use jq_core::midi;
use jq_core::osc::{self, Incoming};
use jq_core::{Compared, LocalSettings, Missed, Notice, RunnerSnapshot, SharedSettings, Told};
use jq_show::paths::MediaIssue;
use jq_show::{Apart, CueId, MediaPlace, Outside, Show, ShowFile, is_inside};

use super::bringing::Picks;
use super::checks::{preview_channels, used_channels};
use super::saving::bring_inside;
use super::{Session, ToneIn};
use crate::redundancy::{Crossed, place_but};
use crate::writer::Key;

/// The number of a newly opened session.
pub(super) fn next_serial() -> u64 {
    static OPENED: AtomicU64 = AtomicU64::new(0);
    OPENED.fetch_add(1, Ordering::Relaxed) + 1
}

/// What a MIDI or OSC message asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    Nothing,
    /// Something that only the computer that leads does.
    Control,
    TakeOver,
}

impl Session {
    /// Another number for each show opened, also for the same one opened again.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn revision(&self) -> u64 {
        self.editor.revision()
    }

    /// Changes whenever [`Self::is_unsaved`] may.
    pub fn saved_mark(&self) -> (u64, u64) {
        (self.editor.revision(), self.saves)
    }

    pub fn is_unsaved(&self) -> bool {
        self.editor.is_dirty()
    }

    /// The user has yet to say whether changes lost in a crash are to be restored.
    pub fn is_undecided(&self) -> bool {
        self.recovery.is_some()
    }

    /// The show was sent by another computer and is kept in a file of the program's own.
    pub fn is_copy(&self) -> bool {
        self.is_copy
    }

    /// The show's file, with the show as edited.
    pub fn edited_file(&self) -> ShowFile {
        let mut file = self.file.clone();
        file.show = self.editor.show().clone();
        file
    }

    pub fn media_dir(&self) -> PathBuf {
        self.file.media_dir()
    }

    pub fn media_place(&self) -> MediaPlace {
        self.file.media_place()
    }

    pub fn file_path(&self) -> &Path {
        &self.file.path
    }

    /// The media files of the show, by their stored paths, once for each use.
    pub fn used_files(&self) -> impl Iterator<Item = &String> {
        self.editor.show().roots().flat_map(jq_show::Cue::media_files)
    }

    /// Counted up whenever other files are used, or one of them may have changed on the disk.
    pub fn media_news(&self) -> u64 {
        self.media_news
    }

    pub fn missing_files(&self) -> HashSet<&String> {
        let missing = self.issues.iter().filter_map(|issue| match issue {
            MediaIssue::Missing { stored, .. } => Some(stored),
            MediaIssue::CaseMismatch { .. } => None,
        });
        missing.collect()
    }

    /// Some media files are still being looked at.
    pub fn is_reading_media(&self) -> bool {
        let is_read = |file: &String| {
            self.states.contains_key(file) && self.media.get(file).is_none_or(|media| !media.probing)
        };
        !self.used_files().all(is_read)
    }

    /// Whether the file at `path` can be replaced: nothing plays from it, and this program holds it no longer against
    /// changes, until [`Self::media_placed`].
    pub fn free_media(&mut self, path: &Path) -> bool {
        if self.runner.plays_file(path) {
            return false;
        }
        self.locks.iter_mut().for_each(|lock| lock.release(path));
        true
    }

    /// Files were put in their place: they are held against changes in show mode.
    pub fn media_placed(&mut self, files: Vec<PathBuf>) {
        if self.settings.show_mode {
            for path in &files {
                self.locks.iter_mut().for_each(|lock| lock.release(path));
            }
            // (One that cannot be locked is only less safe.)
            self.lock_files(files, &mut Vec::new());
        }
    }

    pub fn has_audio(&self) -> bool {
        self.audio_error.is_none() && self.output.lost().is_none()
    }

    /// Makes this the session of a show sent by another computer: its media files are in `media`, it is not among the
    /// shows of this computer, and nobody is asked about changes lost in a crash, which are simply restored.
    pub fn become_copy(&mut self, media: MediaPlace, notices: &mut Vec<Notice>) {
        self.is_copy = true;
        self.set_media_at(media);
        self.recover(true, notices);
    }

    /// The same for a show of this computer's own that goes on as the other one's: what plays plays on. Its file stays as
    /// it is, with the changes not saved in an autosave beside it.
    pub fn go_on_as_copy(&mut self, path: PathBuf, media: MediaPlace) {
        self.keep_autosave();
        self.recovery = None;
        self.is_copy = true;
        let before = self.media_place();
        self.file = ShowFile::new(path, self.editor.show().clone());
        self.file.media_at = Some(before);
        self.set_media_at(media);
    }

    /// Writes an autosave of what is not saved, to be offered when the show is opened again.
    pub fn keep_autosave(&self) {
        if self.is_copy || self.recovery.is_some() || !self.editor.is_dirty() {
            return;
        }
        let file = self.edited_file();
        self.writer.submit(Some(Key::new(file.autosave_path(), "autosave")), move || {
            file.write_autosave(&file.show)
                .map_err(|e| Notice::AutosaveFailed { error: e.to_string().into() })
        });
    }

    /// The media files of a copy are in `media`, whatever the show says.
    pub fn set_media_at(&mut self, media: MediaPlace) {
        if self.file.media_at.as_ref() == Some(&media) {
            return;
        }
        self.file.media_at = Some(media);
        self.media_dir_changed();
        // (What is there comes in with the watcher: the folder may be one that does not answer.)
        self.refresh_media(false);
    }

    /// The show is edited here from now on: files added from outside the media folder are this computer's own.
    pub fn edit_media_here(&mut self) {
        let place = self.file.media_place();
        let is_elsewhere = |outside: &Outside| matches!(outside.which, Apart::AllBut(_));
        if place.outside.as_deref().is_some_and(is_elsewhere) {
            let own =
                place.as_own(self.editor.history().flat_map(Show::roots).flat_map(jq_show::Cue::media_files));
            self.file.media_at = Some(own.clone());
            self.runner.set_media_place(own);
            self.refresh_media(false);
        }
    }

    /// The other way round: the copy goes on in this computer's own file of the show, which has `version` and is kept
    /// beside it when the show is saved. Until then its changes count as not saved. The show names the files that came from
    /// outside the other one's media folder by where they are in this one's from now on, so that they are found without
    /// anything else known: at the path they had there may be another file of this computer's.
    pub fn go_on_as_own(&mut self, path: PathBuf, version: u64) {
        let media = self.file.media_place();
        self.is_copy = false;
        if self
            .editor
            .history()
            .flat_map(Show::roots)
            .flat_map(jq_show::Cue::media_files)
            .any(|stored| media.elsewhere(stored).is_some())
        {
            self.clipboard.iter_mut().for_each(|cue| bring_inside(cue, &media));
            self.editor.amend(|show| show.change_roots(|cue| bring_inside(cue, &media)));
            self.bring_working_inside(&media);
            // (What is in memory stays there: the files are the same.)
            self.runner.set_show(self.editor.show().clone());
        }
        self.file = ShowFile::new(path, self.editor.show().clone());
        if media.dir != self.file.media_dir() {
            self.file.media_at = Some(media.dir.into());
        }
        self.runner.set_media_place(self.file.media_place());
        self.refresh_media(false);
        self.file.replaces_version(version);
        self.editor.mark_converted();
        self.saves += 1;
        // An autosave beside it is due.
        self.autosaved = u64::MAX;
        self.remember_path();
    }

    /// Goes on with `show` as it was edited on the other computer, and writes it (`json`) to this one's copy.
    pub fn receive(&mut self, show: Show, json: String) {
        self.editor.receive(show);
        self.autosaved = self.editor.revision();
        self.last_run = None;
        self.clipboard.clear();
        self.clipboard_files = Picks::default();
        self.auto_normalize.clear();
        (self.search, self.found) = (None, None);
        self.show_changed();
        let file = self.edited_file();
        self.writer.submit(Some(Key::new(file.path.clone(), "copy")), move || {
            let folder = std::fs::create_dir_all(file.dir());
            let written = folder.map_err(|e| e.to_string());
            written
                .and_then(|()| file.save_json(json.as_bytes()).map_err(|e| e.to_string()))
                .and_then(|()| file.remove_autosave().map_err(|e| e.to_string()))
                .map_err(|error| Notice::AutosaveFailed { error: error.into() })
        });
    }

    /// Takes the other computer's version of the show in place of this one, as an edit that is not saved yet.
    ///
    /// Of the files outside the media folder, those that this computer's own version does not have are the other one's: what
    /// is at their paths here is not theirs, so they are missing until the user picks them.
    pub fn take_version(&mut self, show: Show, notices: &mut Vec<Notice>) {
        let own: HashSet<&String> =
            self.editor.history().flat_map(Show::roots).flat_map(jq_show::Cue::media_files).collect();
        let is_theirs = |stored: &&String| !is_inside(stored) && !own.contains(stored);
        let theirs = show.roots().flat_map(jq_show::Cue::media_files).filter(is_theirs).cloned();
        let mut apart = self.files_apart();
        apart.extend(theirs);
        self.set_apart(apart);
        self.editor.change(|own| *own = show);
        self.show_changed();
        self.update_lock(notices);
        self.enforce_show_mode_lock(notices);
    }

    /// The files outside the media folder that are not looked up where the show says.
    pub fn files_apart(&self) -> BTreeSet<String> {
        match self.file.media_place().outside.as_deref() {
            Some(Outside { which: Apart::Only(apart), .. }) => apart.clone(),
            _ => BTreeSet::new(),
        }
    }

    fn set_apart(&mut self, apart: BTreeSet<String>) {
        if apart == self.files_apart() {
            return;
        }
        let place = place_but(self.media_dir(), apart);
        self.runner.set_media_place(place.clone());
        self.file.media_at = Some(place);
    }

    /// The user has picked the file `stored` on this computer.
    pub(super) fn is_picked(&mut self, stored: &str) {
        let mut apart = self.files_apart();
        if apart.remove(stored) {
            self.set_apart(apart);
            // (At its path it is another file from now on.)
            self.media.remove(stored);
            self.states.remove(stored);
        }
    }

    /// Lets `shared` settings of the other computer lie over this one's own, which stay as they are in the settings file;
    /// `None`: this one's own again.
    pub fn share_settings(&mut self, shared: Option<&SharedSettings>, notices: &mut Vec<Notice>) {
        let own = self.own_settings.take();
        if shared.is_none() && own.is_none() {
            return;
        }
        let own = own.unwrap_or_else(|| Box::new(SharedSettings::of(&self.settings)));
        let mut settings = self.settings.clone();
        shared.unwrap_or(&own).lay_over(&mut settings);
        self.own_settings = shared.map(|_| own);
        if settings != self.settings {
            self.settings = settings;
            self.runner.set_settings(self.settings.clone());
            self.listen_osc(notices);
        }
    }

    pub fn has_shared_settings(&self) -> bool {
        self.own_settings.is_some()
    }

    /// Notes what this computer is, and returns whether that is news; the settings file is written by whoever has changed it.
    /// The output is opened again if the pilot tones need more of it than it was opened with and no cue runs; else that waits
    /// until settings are applied again.
    pub fn note_redundancy(
        &mut self,
        redundancy: &jq_core::RedundancySettings,
        notices: &mut Vec<Notice>,
    ) -> bool {
        if self.settings.redundancy == *redundancy {
            return false;
        }
        let tone = |settings: &LocalSettings| (settings.tone_channel(), settings.tone_source());
        let before = tone(&self.settings);
        self.settings.redundancy = redundancy.clone();
        if tone(&self.settings) != before {
            self.runner.set_settings(self.settings.clone());
            let lacks = self.output.needs_channels(self.settings.wanted_channels())
                || (!self.asio_inputs && self.needs_asio_inputs(&self.settings));
            if lacks && self.has_audio() && self.runner.is_idle() {
                self.reopen_audio(notices);
                self.open_preview(notices);
            }
        }
        true
    }

    /// Plays this pilot tone, and tells the output that the show thread moves.
    pub fn play_tone(&self, tone: Option<ToneOut>) {
        self.output.set_tone(tone);
        self.output.give_sign();
    }

    /// Has the other computer's pilot tone listened for where the settings say, or not.
    pub fn listen_for_tone(&mut self, listens: bool) {
        self.captures.listen(self.settings.tone_source().filter(|_| listens));
    }

    pub fn tone_in(&self) -> Option<&ToneIn> {
        self.captures.tone()
    }

    /// What is routed onto the pilot tone's channel.
    pub fn on_tone_channel(&self) -> Vec<Crossed> {
        let Some(tone) = self.settings.tone_channel() else { return Vec::new() };
        let used = used_channels(self.editor.show(), &self.settings).into_iter();
        let busses = used.filter(|(_, channels)| channels.contains(&tone));
        let mut crossed: Vec<Crossed> = busses.filter_map(|(bus, _)| bus.map(Crossed::Bus)).collect();
        // (Also where the preview goes without a setting.)
        if self.settings.preview_device.is_none() && preview_channels(&self.settings).contains(&tone) {
            crossed.push(Crossed::Preview);
        }
        if self.settings.ltc.channel == Some(tone) {
            crossed.push(Crossed::Timecode);
        }
        crossed
    }

    /// Lets go of all that is held by controls, as they do nothing any more, or are other ones now.
    pub fn release_controls(&mut self, now: Instant) {
        self.held.clear();
        self.learning = None;
        self.runner.release_held(now);
    }

    /// What a MIDI message is for, on a computer that does nothing of it.
    pub fn midi_press(&mut self, message: &[u8]) -> Pressed {
        if let Some(device) = self.settings.msc_device
            && midi::msc(message, device).is_some()
        {
            return Pressed::Control;
        }
        let Some(event) = self.midi_decoder.event(message) else { return Pressed::Nothing };
        if midi::takes_over(&self.settings.midi, event) {
            return Pressed::TakeOver;
        }
        let does = midi::on_selected_cue(&self.settings.midi, event).is_some()
            || !midi::actions(self.editor.show(), &self.settings.midi, event).is_empty();
        if does { Pressed::Control } else { Pressed::Nothing }
    }

    /// The same of an OSC message.
    pub fn osc_press(&self, message: &osc::Message) -> Pressed {
        let running = || self.runner.running_roots();
        let named = osc::Named { playhead: self.runner.playhead_cue(), active: &running, selected: None };
        match osc::incoming(self.runner.show(), &named, &message.0, &message.1)[..] {
            [] => Pressed::Nothing,
            [Incoming::TakeOver] => Pressed::TakeOver,
            _ => Pressed::Control,
        }
    }

    /// Does what was done on the other computer. An error: not all of it could be done here.
    pub fn obey(&mut self, told: &Told, now: Instant) -> Result<(), Missed> {
        if told.needs_lengths() {
            self.runner.set_file_lengths(self.file_lengths());
        }
        self.runner.obey(told, now)
    }

    /// Becomes what the other computer's runner was `age` ago ([`jq_core::Runner::take_over_state`]).
    pub fn take_over_state(&mut self, theirs: &RunnerSnapshot, age: Duration, now: Instant) -> Compared {
        self.runner.set_file_lengths(self.file_lengths());
        self.runner.take_over_state(theirs, age, now)
    }

    /// What a line of the command panel would do now.
    pub fn command_plan(&self, command: &Command, selected: &[CueId]) -> Result<Plan, command::Problem> {
        self.with_scene(selected, |scene| command.check(scene))
    }
}

/// Where the copy of the show `id` is kept in the folder `copies`; `name`: of its file.
pub fn copy_path(copies: &Path, id: &str, name: &str) -> PathBuf {
    // (It came over the network.)
    let name = Path::new(name).file_name().map_or_else(|| "Show.jqshow".into(), ToOwned::to_owned);
    copy_folder(copies, id).join(name)
}

/// The folder of that copy.
pub fn copy_folder(copies: &Path, id: &str) -> PathBuf {
    copies.join(id.chars().filter(|char| char.is_ascii_alphanumeric() || *char == '-').collect::<String>())
}
