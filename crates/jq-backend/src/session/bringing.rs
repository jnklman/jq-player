//! What a cue edited apart from the show ([`super::working`]) brings along when it comes into it: files from outside the
//! media folder, which stay where they are and play from there until then, and devices of a library's preset. All of it
//! comes in the one undo step of the cue, or nothing does.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use jq_core::Notice;
use jq_core::error::{AppError, Error};
use jq_i18n::Detail;
use jq_show::paths;
use jq_show::{Cue, CueId, CueKind, DeviceTemplateRef, NetDevice, Show, ShowError, TriggerId};

use super::Session;
use super::checks::check_own_cue;
use super::edit::devices_added;
use super::import::OnClash;
use super::working::{WorkingDone, WorkingId};
use crate::backend::{Reply, Request};
use crate::jobs::{Copy, CopyAll};

/// A file outside the media folder that was picked for a cue which is not in the show yet.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Picked {
    /// Its absolute path, by which the cue has it.
    pub(super) stored: String,
    /// It is to be copied into the media folder, with what was said to a name that is taken there; `None`: it stays where
    /// it is.
    pub(super) copy: Option<Option<OnClash>>,
}

/// Files picked, each once.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Picks(pub(super) Vec<Picked>);

impl Picks {
    /// Of a file picked again the last answer counts.
    pub(super) fn add(&mut self, picked: Picked) {
        self.0.retain(|known| known.stored != picked.stored);
        self.0.push(picked);
    }

    pub(super) fn extend(&mut self, picks: Picks) {
        picks.0.into_iter().for_each(|picked| self.add(picked));
    }

    /// Those that `cues` play.
    pub(super) fn of(&self, cues: &[Cue]) -> Picks {
        let files: HashSet<&String> =
            cues.iter().flat_map(Cue::with_own).flat_map(Cue::media_files).collect();
        Picks(self.0.iter().filter(|picked| files.contains(&picked.stored)).cloned().collect())
    }
}

/// What the cues of a draft need that the show does not have yet: how their files were picked, and devices of presets.
/// Whoever keeps the draft keeps this with it, as it was given last; what the draft no longer uses is left out in the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brought {
    pub(super) picks: Picks,
    pub(super) devices: Vec<NetDevice>,
    /// Devices of the show (by their ids) that a preset saved from the draft has as this template.
    pub(super) templates: Vec<(String, DeviceTemplateRef)>,
    /// Cues that are normalized as soon as their files are measured.
    pub(super) normalize: HashSet<CueId>,
}

/// A cue on its way into the show.
pub(crate) enum Write {
    /// In the place of the one with its id.
    Cue(Box<Cue>),
    /// As the own cue of a trigger, from the working copy.
    Own { host: CueId, trigger: TriggerId, own: Box<Cue>, working: WorkingId },
}

impl Write {
    fn cue_mut(&mut self) -> &mut Cue {
        match self {
            Self::Cue(cue) => cue,
            Self::Own { own, .. } => own,
        }
    }

    fn cue(&self) -> &Cue {
        match self {
            Self::Cue(cue) => cue,
            Self::Own { own, .. } => own,
        }
    }

    fn working(&self) -> Option<WorkingId> {
        match self {
            Self::Cue(_) => None,
            Self::Own { working, .. } => Some(*working),
        }
    }
}

/// Who waits for it.
pub(crate) enum Answer {
    Show(Reply),
    Working(Reply<WorkingDone>),
}

impl Answer {
    /// `result`: the revision of the view that shows it.
    pub(crate) fn send(self, result: Result<u64, Error>) {
        match self {
            Self::Show(reply) => drop(reply.send(result)),
            Self::Working(reply) => drop(reply.send(result.map(WorkingDone::Written))),
        }
    }
}

/// A cue that waits for its files to be copied. Dropped, it leaves none of them.
pub(super) struct Bringing {
    copies: CopyAll,
    write: Write,
    brought: Brought,
    /// Files by the paths the cue has them by, and those it gets.
    names: Vec<(String, String)>,
    /// The media folder they are copied into.
    media_dir: PathBuf,
    notices: Vec<Notice>,
    answer: Answer,
}

impl Bringing {
    pub(super) fn files(&self) -> impl Iterator<Item = &Copy> {
        self.copies.files.iter()
    }
}

/// What came of a cue that was to come into the show, for whoever waits for it.
pub(crate) type Brings = Option<(Answer, Result<(), Error>)>;

impl Session {
    /// Puts a cue into the show, with what it brings along, as one undo step. If files have to be copied for it, it comes
    /// once they are all there ([`Self::collect_brought`]), and `None` is returned. A failure leaves everything as it was.
    pub(crate) fn bring(
        &mut self,
        write: Write,
        brought: Brought,
        answer: Answer,
        notices: &mut Vec<Notice>,
    ) -> Brings {
        let mut told = Vec::new();
        let (names, copies) = match self.plan(&write, &brought, &mut told) {
            Ok(planned) => planned,
            Err(e) => return Some((answer, Err(e))),
        };
        if copies.is_empty() {
            let done = self.write(write, brought, &names);
            if done.is_ok() {
                notices.append(&mut told);
            }
            return Some((answer, self.tell_devices(done, notices)));
        }
        let news = self.midi_tx.clone();
        let copies = CopyAll::start(copies, move || drop(news.send(Request::FilesBrought)));
        let media_dir = self.file.media_dir();
        self.mark_applying(write.working(), true);
        self.bringing = Some(Bringing { copies, write, brought, names, media_dir, notices: told, answer });
        None
    }

    /// Whether it can be done, the names of its files afterwards and what is to be copied (source, target, stored path).
    #[allow(clippy::type_complexity)]
    fn plan(
        &mut self,
        write: &Write,
        brought: &Brought,
        notices: &mut Vec<Notice>,
    ) -> Result<(Vec<(String, String)>, Vec<(PathBuf, PathBuf, String)>), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        if self.bringing.is_some() {
            return Err(AppError::WorkingCopyBusy.into());
        }
        self.check_write(write)?;
        self.planned.clear();
        let names = self.copy_picked(&brought.picks.of(std::slice::from_ref(write.cue())), notices);
        let planned = std::mem::take(&mut self.planned);
        Ok((names?, planned))
    }

    /// Whether the show can have it as it is now.
    fn check_write(&self, write: &Write) -> Result<(), Error> {
        match write {
            Write::Cue(cue) => self.check_cues(&mut [Cue::clone(cue)]),
            Write::Own { host, trigger, own, .. } => {
                let host = self.editor.show().cue(*host).ok_or(ShowError::CueNotFound)?;
                host.trigger(*trigger).ok_or(AppError::WorkingCopyGone)?;
                check_own_cue(self.editor.show(), own)
            }
        }
    }

    /// Plans the copies of these files; returns the paths they are stored by and those they get.
    fn copy_picked(
        &mut self,
        picks: &Picks,
        notices: &mut Vec<Notice>,
    ) -> Result<Vec<(String, String)>, Error> {
        let media = paths::real_or_given(&self.file.media_dir());
        let mut names = Vec::new();
        for Picked { stored, copy } in &picks.0 {
            let Some(choice) = copy else { continue };
            let gone = |e: std::io::Error| AppError::MediaNotCopied {
                error: paths::file_detail(stored, Detail::text(e.to_string())),
            };
            let source = paths::real_path(Path::new(stored)).map_err(gone)?;
            let name = match paths::relativize(&media, &source) {
                Some(inside) => inside,
                None => self.copy_in(source, *choice, notices)?,
            };
            names.push((stored.clone(), name));
        }
        Ok(names)
    }

    /// Whether a cue waits for its files.
    pub(crate) fn is_bringing(&self) -> bool {
        self.bringing.is_some()
    }

    /// Puts the cue that has waited for its files into the show, if they are all there. `refused`: it may not come any
    /// more. It leaves no files then.
    pub(crate) fn collect_brought(&mut self, refused: Option<Error>, notices: &mut Vec<Notice>) -> Brings {
        let copied = self.bringing.as_ref()?.copies.result();
        let failure = match (refused, copied) {
            (Some(refused), _) => Some(refused),
            (None, Some(Err(error))) => Some(AppError::MediaNotCopied { error }.into()),
            (None, Some(Ok(()))) if self.settings.show_mode => Some(AppError::ShowModeLocked.into()),
            (None, Some(Ok(()))) => None,
            (None, None) => return None,
        };
        let Bringing { copies, write, brought, names, media_dir, notices: mut told, answer } =
            self.bringing.take()?;
        self.mark_applying(write.working(), false);
        if let Some(failure) = failure {
            return Some((answer, Err(failure)));
        }
        if media_dir != self.file.media_dir() {
            let error = Detail::OutsideMedia;
            return Some((answer, Err(AppError::MediaNotCopied { error }.into())));
        }
        let done = self.write(write, brought, &names);
        if done.is_ok() {
            copies.keep();
            notices.append(&mut told);
        }
        Some((answer, self.tell_devices(done, notices)))
    }

    /// Nobody waits any more for the cue with this id that is still to come into the show.
    pub(crate) fn stop_bringing(&mut self, id: CueId) {
        if self.bringing.as_ref().is_some_and(|bringing| bringing.write.cue().id == id) {
            self.drop_bringing();
        }
    }

    /// The same for what comes from this working copy.
    pub(super) fn stop_bringing_own(&mut self, working: WorkingId) {
        if self.bringing.as_ref().is_some_and(|bringing| bringing.write.working() == Some(working)) {
            self.drop_bringing();
        }
    }

    /// No cue waits for its files any more, and none of them stays.
    pub(crate) fn drop_bringing(&mut self) {
        if let Some(bringing) = self.bringing.take() {
            self.mark_applying(bringing.write.working(), false);
            bringing.answer.send(Err(AppError::WorkingCopyGone.into()));
        }
    }

    /// The one undo step; returns the devices that came with it.
    fn write(
        &mut self,
        mut write: Write,
        mut brought: Brought,
        names: &[(String, String)],
    ) -> Result<Vec<NetDevice>, Error> {
        self.check_write(&write)?;
        let cue = write.cue_mut();
        rename_files(cue, names);
        settle_devices(self.editor.show(), &mut brought.devices, cue);
        let used = used_devices(cue);
        brought.devices.retain(|device| used.contains(&device.id));
        let normalize: Vec<CueId> = cue
            .with_own()
            .into_iter()
            .map(|cue| cue.id)
            .filter(|id| brought.normalize.contains(id))
            .collect();
        for picked in brought.picks.of(std::slice::from_ref(cue)).0 {
            self.is_picked(&picked.stored);
        }

        let before = self.editor.revision();
        if !brought.devices.is_empty() || !brought.templates.is_empty() {
            let Brought { devices, templates, .. } = &brought;
            self.editor.change(|show| add_devices(show, devices, templates));
        }
        let joins = self.editor.revision() != before;
        let working = write.working();
        match write {
            Write::Cue(cue) => self.update_cues(vec![*cue])?,
            Write::Own { host, trigger, mut own, .. } => {
                let show = self.editor.show();
                own.cap_changed_levels(show.cue(own.id), show.level_limits);
                self.editor.change(|show| {
                    if let Some(trigger) = show.cue_mut(host).and_then(|host| host.trigger_mut(trigger)) {
                        trigger.starts = Some(jq_show::CueStart::Own(own));
                    }
                });
            }
        }
        if joins {
            self.editor.join_last();
        }
        self.auto_normalize.extend(normalize);
        // What was copied from the draft is in the media folder from now on, so a paste copies no file again.
        self.clipboard.iter_mut().for_each(|cue| rename_files(cue, names));
        self.clipboard_files.0.retain(|picked| !names.iter().any(|(stored, _)| *stored == picked.stored));
        if let Some(working) = working {
            self.close_working(working);
        }
        self.run_auto_normalize();
        self.show_changed();
        Ok(brought.devices)
    }

    /// Tells of the devices that came along.
    fn tell_devices(
        &self,
        done: Result<Vec<NetDevice>, Error>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        notices.extend(devices_added(done?));
        Ok(())
    }

    /// Takes the files of cues pasted from the clipboard, if they were copied from a draft that has not come into the show:
    /// another draft keeps them as they were picked, the show gets them now.
    pub(super) fn take_picked(&mut self, cues: &mut [Cue], notices: &mut Vec<Notice>) -> Result<(), Error> {
        let picked = self.clipboard_files.of(cues);
        if let Some(picks) = &mut self.picks {
            picks.extend(picked);
            return Ok(());
        }
        let names = self.copy_picked(&picked, notices)?;
        cues.iter_mut().for_each(|cue| rename_files(cue, &names));
        picked
            .0
            .iter()
            .filter(|picked| picked.copy.is_none())
            .for_each(|picked| self.is_picked(&picked.stored));
        Ok(())
    }
}

/// Has `cue`, with own cues of triggers, play the files by their new names.
fn rename_files(cue: &mut Cue, names: &[(String, String)]) {
    cue.visit_mut(&mut |cue| {
        // (A group's files are those of the cues in it.)
        let files = if cue.is_group() { Vec::new() } else { cue.media_files_mut() };
        for file in files {
            if let Some((_, name)) = names.iter().find(|(stored, _)| stored == file) {
                file.clone_from(name);
            }
        }
    });
}

/// Adds devices, and the templates to those that have none.
pub(super) fn add_devices(show: &mut Show, devices: &[NetDevice], templates: &[(String, DeviceTemplateRef)]) {
    for device in devices {
        if show.devices.iter().all(|known| known.id != device.id) {
            show.devices.push(device.clone());
        }
    }
    for device in show.devices.iter_mut().filter(|device| device.template.is_none()) {
        device.template =
            templates.iter().find(|(id, _)| *id == device.id).map(|(_, template)| template.clone());
    }
}

/// Brings devices in line with what the show has got since they were made for `cue`: one of the same template there is
/// used instead, and one whose id is taken there gets another.
fn settle_devices(show: &Show, devices: &mut Vec<NetDevice>, cue: &mut Cue) {
    let mut ids: Vec<(String, String)> = Vec::new();
    let mut taken: Vec<String> =
        show.devices.iter().chain(&*devices).map(|device| device.id.clone()).collect();
    devices.retain_mut(|device| {
        let same = |known: &&NetDevice| device.template.is_some() && known.template == device.template;
        if let Some(same) = show.devices.iter().find(same) {
            ids.push((device.id.clone(), same.id.clone()));
            return false;
        }
        if show.devices.iter().any(|known| known.id == device.id) {
            let known: Vec<&str> = taken.iter().map(String::as_str).collect();
            let id = jq_library::unique_id(&device.id, &known);
            ids.push((std::mem::replace(&mut device.id, id.clone()), id.clone()));
            taken.push(id);
        }
        true
    });
    jq_library::map_devices(cue, &|device| {
        let new = ids.iter().find(|(old, _)| old == device).map_or(device, |(_, new)| new);
        Some(new.to_owned())
    });
}

/// The ids of the devices that `cue` and the own cues of its triggers send to.
fn used_devices(cue: &Cue) -> HashSet<String> {
    let of = |cue: &Cue| match &cue.kind {
        CueKind::Osc(osc) => osc.device.clone(),
        _ => None,
    };
    cue.with_own().into_iter().filter_map(of).collect()
}
