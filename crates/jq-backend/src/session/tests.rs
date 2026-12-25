use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime};

use jq_audio::{AudioError, AudioOutput, DeviceProbe};
use jq_core::error::{AppError, Error};
use jq_core::keys::{self, ControlAction};
use jq_core::{
    BusSide, CueName, FileLoader, InputProblem, LocalSettings, NewShowOptions, Notice, OutputMatrix,
    PeakCache, Route, Runner, SaveAsOptions, SelectionMode, command, midi, osc,
};
use jq_i18n::t;
use jq_media::loudness::Loudness;
use jq_show::{
    BoardPage, Bus, BusSend, ButtonAction, ButtonContent, ButtonId, ButtonLink, Cell, Chord, ControlKind,
    Cue, CueId, CueKind, DeviceTemplateRef, Editor, Exclusive, Follow, FollowWhen, GoToCue, GroupCue, Input,
    LevelLimits, LiveCue, MAX_BUSSES, MAX_COUNTDOWN, NetDevice, Numbering, OscCue, ParamValue, PlaylistCue,
    PositionTo, PreviousKeyword, Repeat, SILENCE_DB, SceneCue, SecondTrigger, Show, ShowError, ShowFile,
    SoundCue, Stopwatch, Targets, ValueIssue, WaitCue, paths,
};

use super::checks::*;
use super::control::LearnTarget;
use super::devices::audio_reopen;
use super::edit::{EditOp, Nudge, control_title, nudge};
use super::import::{Import, OnClash};
use super::loudness::{NORMALIZE_CEILING, normalization, set_offsets};
use super::media::{MediaFile, media_in, media_users, replace_media_path};
use super::problems::*;
use super::saving::AUTOSAVE_DELAY;
use super::*;
use crate::library::Libraries;
use crate::save_as::Prepared;
use crate::writer::Writer;

mod board;
mod clipboard;
mod commands;
mod control;
mod devices;
mod edit;
mod media;
mod presets;
mod problems;
mod saving;
mod settings;

fn device(max_channels: Option<u16>) -> DeviceProbe {
    DeviceProbe { name: "AG08".into(), max_channels }
}

pub(super) fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("jq-session-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A new show in `dir` with the settings file next to it.
fn open_session(dir: &Path, writer: &Writer) -> Session {
    open_session_with(dir, writer, Libraries::bundled(), &mut Vec::new())
}

/// [`open_session`] with these cue libraries; `notices` as given on opening.
fn open_session_with(
    dir: &Path,
    writer: &Writer,
    libraries: Libraries,
    notices: &mut Vec<Notice>,
) -> Session {
    open_session_on(dir, writer, libraries, Arc::new(FakeInputs::default()), notices)
}

/// [`open_session_with`], with these audio inputs.
pub(super) fn open_session_on(
    dir: &Path,
    writer: &Writer,
    libraries: Libraries,
    inputs: Arc<dyn InputOpener>,
    notices: &mut Vec<Notice>,
) -> Session {
    let file = ShowFile::load(&dir.join("Show.jqshow"))
        .or_else(|_| ShowFile::create(dir, Show { name: "Show".into(), ..Show::default() }, false, true))
        .unwrap();
    let (midi_tx, _) = std::sync::mpsc::channel();
    let peaks = Arc::new(PeakCache::disabled());
    let libraries = Arc::new(libraries);
    Session::open(
        file,
        false,
        dir.join("settings.json"),
        peaks,
        writer.clone(),
        midi_tx,
        libraries,
        inputs,
        notices,
    )
}

/// Lets the saves under way end; `answer` is what the operator is told.
fn saved(session: &mut Session, writer: &Writer, answer: &Receiver<Result<u64, Error>>) -> Result<(), Error> {
    writer.flush_all();
    for (reply, result) in session.collect_saves(&mut Vec::new()) {
        let _ = reply.send(result.map(|()| 1));
    }
    answer.try_recv().expect("an answer").map(|_| ())
}

fn save(session: &mut Session, writer: &Writer) -> Result<(), Error> {
    let (reply, answer) = mpsc::channel();
    session.save(reply);
    saved(session, writer, &answer)
}

fn save_as(session: &mut Session, writer: &Writer, prepared: Prepared) -> Result<(), Error> {
    let (reply, answer) = mpsc::channel();
    session.save_as(prepared, SaveAsOptions::default(), reply);
    saved(session, writer, &answer)
}

/// Collects background work until `done` (or too long).
fn tick_until(session: &mut Session, notices: &mut Vec<Notice>, done: impl Fn(&Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(session) {
        assert!(Instant::now() < deadline, "nothing happened: {notices:?}");
        session.media_tick(notices);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Makes an edit and lets the autosave queue it.
fn edit_and_autosave(session: &mut Session, name: &str) {
    session.rename(name).unwrap();
    let now = Instant::now();
    session.autosave_tick(now);
    session.autosave_tick(now + AUTOSAVE_DELAY * 2);
}

fn live(number: &str, live: LiveCue) -> Cue {
    Cue { number: number.into(), ..Cue::new(CueKind::Live(live)) }
}

fn edit(session: &mut Session, op: EditOp) -> Result<(), Error> {
    session.edit(op, &mut Vec::new())
}

fn numbers(cues: &[Cue]) -> Vec<&str> {
    cues.iter().map(|c| c.number.as_str()).collect()
}

fn group_cues(session: &Session, id: CueId) -> &[Cue] {
    match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Group(g) => &g.cues,
        _ => panic!("not a group"),
    }
}

fn add_wait(session: &mut Session) -> CueId {
    edit(session, EditOp::AddWait { index: None, group: None }).unwrap();
    session.editor.show().cues.last().unwrap().id
}

/// How problems name a cue with a number and no title.
fn number(number: &str) -> CueName {
    CueName { number: number.into(), title: String::new() }
}
