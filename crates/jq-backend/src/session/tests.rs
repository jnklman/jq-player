use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime};

use jq_audio::{AudioError, AudioOutput, DeviceProbe};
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
use crate::error::{AppError, Error};
use crate::library::Libraries;
use crate::save_as::Prepared;
use crate::writer::Writer;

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

/// A load at a time does not wait for the lengths read in the background: one still being read is read at once.
#[test]
fn a_load_reads_the_lengths_still_being_read() {
    let dir = tempdir("lengths");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.file.media_dir();
    std::fs::create_dir_all(&media).unwrap();
    let frames = crate::remote::render::RATE as usize / 2;
    let mut wav = crate::remote::render::wav_header(frames).to_vec();
    wav.resize(wav.len() + frames * 4, 0);
    std::fs::write(media.join("Half.wav"), wav).unwrap();
    session.media.insert("Half.wav".into(), MediaFile::new(false));
    let lengths = session.file_lengths();
    assert_eq!(lengths.get(&paths::resolve(&media, "Half.wav")), Some(&0.5));
    let _ = std::fs::remove_dir_all(&dir);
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

#[test]
fn settings_are_written_in_the_background() {
    let dir = tempdir("settings");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let release = writer.hold();
    session.set_layout(Some(serde_json::json!({ "root": "cues" })));
    session.set_selection_mode(SelectionMode::PlayheadFollows);
    session.set_audio_dir(Some(dir.clone()));
    // The show thread went on without waiting for the disk.
    let path = dir.join("settings.json");
    assert_eq!(LocalSettings::load(&path, "x").unwrap().layout, None);
    drop(release);
    writer.flush_all();
    let saved = LocalSettings::load(&path, &session.file.show.id.to_string()).unwrap();
    assert_eq!(saved.layout, Some(serde_json::json!({ "root": "cues" })));
    assert_eq!((saved.selection_mode, saved.audio_dir), (SelectionMode::PlayheadFollows, Some(dir.clone())));
    assert!(notices.try_iter().next().is_none());

    // A failed write is reported, not lost silently.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    session.set_audio_dir(None);
    writer.flush_all();
    let failed: Vec<Notice> = notices.try_iter().collect();
    assert!(matches!(&failed[..], [Notice::SettingsNotSaved { .. }]), "{failed:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn how_shows_are_created_is_remembered() {
    let dir = tempdir("remember");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let new_show = NewShowOptions { dir: Some(dir.clone()), create_media: false, ..Default::default() };
    let save_as = SaveAsOptions { create_folder: false, copy_media: false };
    session.remember_new_show(new_show.clone());
    session.remember_save_as(save_as);
    // Settings sent by the UI leave them alone.
    session.set_settings(LocalSettings::default(), &mut Vec::new()).unwrap();
    writer.flush_all();
    let saved = LocalSettings::load_general(&dir.join("settings.json")).unwrap();
    assert_eq!((saved.new_show, saved.save_as), (new_show, save_as));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_autosave_is_backed_up_before_it_is_overwritten() {
    let dir = tempdir("autosave-unreadable");
    let (writer, _notices) = Writer::spawn();
    drop(open_session(&dir, &writer));
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(dir.join("Show.jqshow.autosave"), "{ damaged").unwrap();
    let mut notices = Vec::new();
    let mut session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
    let backup = dir.join("Show.jqshow.autosave.bak");
    let shown = backup.display().to_string();
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::AutosaveUnreadable { backup: Some(b), .. } if *b == shown)),
        "{notices:?}"
    );
    edit_and_autosave(&mut session, "Changed");
    writer.flush_all();
    assert!(session.file.load_autosave().unwrap().is_some(), "overwritten");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "{ damaged");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn level_limits_of_a_show_edited_by_hand_are_brought_into_range() {
    let dir = tempdir("limits");
    let (writer, _notices) = Writer::spawn();
    let show = |max_db, min_db| Show {
        name: "Show".into(),
        level_limits: LevelLimits { max_db, min_db },
        ..Show::default()
    };
    let path = dir.join("Show.jqshow");
    let open = |show: Show| {
        std::fs::create_dir_all(dir.join("media")).unwrap();
        ShowFile::new(path.clone(), show).save().unwrap();
        let mut notices = Vec::new();
        let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
        let corrected = notices.iter().any(|n| matches!(n, Notice::LevelLimitsCorrected { .. }));
        (session, corrected)
    };
    let (mut session, corrected) = open(show(100.0, -60.0));
    let limits = LevelLimits { max_db: 24.0, min_db: -60.0 };
    assert_eq!((session.editor.show().level_limits, corrected), (limits, true));
    assert_eq!(session.runner.show().level_limits, limits);
    // So are those of a restored autosave.
    session.recovery = Some((show(3.0, 3.0), SystemTime::now()));
    let mut notices = Vec::new();
    session.recover(true, &mut notices);
    let limits = LevelLimits { max_db: 3.0, min_db: -3.0 };
    assert_eq!(session.editor.show().level_limits, limits);
    assert!(matches!(notices[..], [Notice::LevelLimitsCorrected { min_db: -3.0, max_db: 3.0 }]));
    assert!(session.check_level_limits(limits).is_ok(), "as the settings accept them");

    let (session, corrected) = open(show(24.0, -100.0));
    assert_eq!((session.editor.show().level_limits.max_db, corrected), (24.0, false));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_show_saved_as_has_its_own_id_and_machine_settings() {
    let dir = tempdir("save-as-id");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let old = session.file.show.id;
    session.settings.set_pair("main", 3);
    session.settings.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
    session.save_settings();
    session.rename("Changed").unwrap();
    let prepared = Prepared {
        path: dir.join("Copy.jqshow"),
        media_root: "media".into(),
        created: None,
        copied: None,
        warnings: Vec::new(),
    };
    save_as(&mut session, &writer, prepared).unwrap();
    let new = session.editor.show().id;
    assert_ne!(new, old);
    assert_eq!(session.runner.show().id, new, "still the same show for a reopened device");
    assert_eq!(ShowFile::load(&dir.join("Copy.jqshow")).unwrap().show.id, new);
    assert_eq!(ShowFile::load(&dir.join("Show.jqshow")).unwrap().show.id, old);
    writer.flush_all();
    let of = |id: uuid::Uuid| LocalSettings::load(&dir.join("settings.json"), &id.to_string()).unwrap();
    assert_eq!((of(new).output_routing, of(new).osc_hosts), (of(old).output_routing, of(old).osc_hosts));
    assert_eq!(of(new).pair_of("main"), Some(3));

    // From now on each has its own.
    session.settings.set_pair("main", 5);
    session.save_settings();
    writer.flush_all();
    assert_eq!((of(new).pair_of("main"), of(old).pair_of("main")), (Some(5), Some(3)));
    // An undo does not bring the old show's id back.
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().id, new);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Saving directly in a folder the operator chose: if it is refused, only
/// what was made for the new show goes, never the folder.
#[test]
fn a_refused_save_as_leaves_the_chosen_folder_alone() {
    let dir = tempdir("save-as-refused");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let target = dir.join("Other");
    std::fs::create_dir_all(target.join("media")).unwrap();
    std::fs::write(target.join("notes.txt"), b"x").unwrap();
    let prepared = || Prepared {
        path: target.join("Copy.jqshow"),
        media_root: "media".into(),
        created: Some(target.join("media")),
        copied: Some(Vec::new()),
        warnings: Vec::new(),
    };
    session.settings.show_mode = true;
    assert!(save_as(&mut session, &writer, prepared()).is_err());
    assert!(!target.join("media").exists());
    assert!(target.join("notes.txt").is_file());

    session.settings.show_mode = false;
    std::fs::create_dir(target.join("media")).unwrap();
    save_as(&mut session, &writer, prepared()).unwrap();
    assert_eq!(session.file.path, target.join("Copy.jqshow"));
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Copy");
    assert!(target.join("notes.txt").is_file());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unplugged_device_keeps_its_name() {
    let dir = tempdir("device-names");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = "wasapi:{0.0.0.00000000}.{1234}".to_string();
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    session.settings.device = Some(id.clone());
    session.remember_device_names();
    let name = session.output.info().device.clone();
    assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));

    // Not open (unplugged): the last known name stays, and is saved.
    session.audio_error = Some(AudioError::DeviceNotFound(id.clone()));
    session.remember_device_names();
    assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));
    writer.flush_all();
    let saved = LocalSettings::load(&dir.join("settings.json"), "x").unwrap();
    assert_eq!(saved.device_names, BTreeMap::from([(id, name)]));

    // A device no longer set is forgotten; settings never set the names.
    session.settings.device = Some("other".into());
    session.remember_device_names();
    assert!(session.settings.device_names.is_empty());
    session.audio_error = None;
    let mut settings = session.settings.clone();
    settings.device_names.insert("x".into(), "y".into());
    session.set_settings(settings, &mut Vec::new()).ok();
    assert!(!session.settings.device_names.contains_key("x"));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_device_failing_again_is_not_told_again() {
    let dir = tempdir("failing-again");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let busy = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let failures = |notices: &[Notice]| {
        notices
            .iter()
            .filter(|n| matches!(n, Notice::MidiInFailed { .. } | Notice::OscListenFailed { .. }))
            .count()
    };
    let mut notices = Vec::new();
    let settings = LocalSettings {
        midi_in: Some("no such port".into()),
        osc_listen: Some(port),
        ..session.settings.clone()
    };
    session.set_settings(settings, &mut notices).unwrap();
    assert_eq!(failures(&notices), 2, "{notices:?}");

    // Switching modes tries both again, quietly.
    for show_mode in [true, false] {
        let mut notices = Vec::new();
        let settings = LocalSettings { show_mode, ..session.settings.clone() };
        session.set_settings(settings, &mut notices).unwrap();
        assert_eq!(failures(&notices), 0, "{notices:?}");
        assert!(session.midi_error.is_some() && session.osc_in.error.is_some());
    }

    // Another port failing for the same reason is told.
    let other = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let mut notices = Vec::new();
    let port = other.local_addr().unwrap().port();
    let settings = LocalSettings { osc_listen: Some(port), ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    assert!(matches!(&notices[..], [Notice::OscListenFailed { port: p, .. }] if *p == port), "{notices:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn osc_is_received_as_packets_and_as_text_on_ports_of_their_own() {
    let dir = tempdir("osc-ports");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let (tx, received) = mpsc::channel();
    session.midi_tx = tx;
    // Two ports that are free.
    let ports = {
        let free = || std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        [free(), free()].map(|socket| socket.local_addr().unwrap().port())
    };
    let packet = osc::encode(&jq_show::OscMessage { address: "/panic".into(), args: vec![] }).unwrap();
    let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let next = || match received.recv_timeout(Duration::from_secs(60)) {
        Ok(Request::Osc(messages)) => messages,
        _ => panic!("no OSC came in"),
    };
    // Then exchanged.
    for [packets, text] in [ports, [ports[1], ports[0]]] {
        let mut notices = Vec::new();
        let settings = LocalSettings {
            osc_listen: Some(packets),
            osc_text_listen: Some(text),
            ..session.settings.clone()
        };
        session.set_settings(settings, &mut notices).unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        out.send_to(&packet, ("127.0.0.1", packets)).unwrap();
        assert_eq!(next(), [("/panic".to_owned(), vec![])]);
        out.send_to(b"/go\n/stop", ("127.0.0.1", text)).unwrap();
        assert_eq!(next(), [("/go".to_owned(), vec![]), ("/stop".to_owned(), vec![])]);
    }
    // One port cannot take both.
    let mut notices = Vec::new();
    let settings = LocalSettings { osc_listen: Some(ports[0]), ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    assert!(
        matches!(&notices[..], [Notice::OscListenFailed { port, .. }] if *port == ports[0]),
        "{notices:?}"
    );
    assert_eq!(session.osc_text_in.view().listening, Some(ports[0]), "the other still listens");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_addresses_osc_may_come_from_take_effect_at_once() {
    let dir = tempdir("osc-senders");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let port = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let mut set = |allow_only: bool, allowed: &[&str]| {
        let settings = LocalSettings {
            osc_listen: Some(port),
            osc_allow_only: allow_only,
            osc_allowed: allowed.iter().map(|&entry| entry.into()).collect(),
            ..session.settings.clone()
        };
        let mut notices = Vec::new();
        let set = session.set_settings(settings, &mut notices);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(session.osc_in.view().listening, Some(port));
        set.map(|()| session.osc_in.allowed.clone())
    };
    assert_eq!(set(false, &["10.0.0.5"]), Ok(None));
    assert_eq!(set(true, &["10.0.0.5"]), Ok(Some(vec!["10.0.0.5".parse().unwrap()])));
    assert_eq!(set(true, &["10.0.0.5", "desk"]), Err(AppError::OscSender { entry: "desk".into() }.into()));
    assert_eq!(set(true, &[]), Ok(Some(vec![])));
    assert_eq!(set(false, &[]), Ok(None));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn routing_a_device_lacks_stays_silent_unless_set_now() {
    let dir = tempdir("missing-channels");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    // As after switching from a bigger device: the preview pair is gone.
    session.settings.channels = Some(2);
    session.settings.preview_channel = Some(3);
    let mut notices = Vec::new();
    let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
    assert!(session.set_settings(settings, &mut notices).is_ok());
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::BusChannels { bus: None, missing, .. } if *missing == [3, 4])),
        "{notices:?}"
    );
    assert_eq!(session.settings.fade_all, 2.0);

    // Routing set now must exist.
    let settings = LocalSettings { preview_channel: Some(5), ..session.settings.clone() };
    assert!(session.set_settings(settings, &mut Vec::new()).is_err());
    assert_eq!(session.settings.preview_channel, Some(3));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tried_preview_level_is_not_stored() {
    let dir = tempdir("preview-level");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let stored = || {
        writer.flush_all();
        LocalSettings::load_general(&dir.join("settings.json")).unwrap().preview_level_db
    };
    let at =
        |level: f64, session: &Session| LocalSettings { preview_level_db: level, ..session.settings.clone() };
    session.set_settings(at(-6.0, &session), &mut Vec::new()).unwrap();
    assert_eq!(stored(), -6.0);
    session.hear_preview_level(Some(-20.0));
    // Something else is stored meanwhile.
    session.set_audio_dir(Some(dir.clone()));
    assert_eq!((stored(), session.settings.preview_level_db), (-6.0, -6.0));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        assert_eq!(session.set_settings(at(db, &session), &mut Vec::new()), Err(refused.into()));
    }
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tried_matrix_is_not_stored() {
    use jq_core::OutputLevels;
    let dir = tempdir("output-levels");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = session.file.show.id.to_string();
    let stored = || {
        writer.flush_all();
        OutputMatrix::of(&LocalSettings::load(&dir.join("settings.json"), &id).unwrap())
    };
    let with = |levels: &OutputLevels, session: &Session| LocalSettings {
        output_levels: levels.clone(),
        ..session.settings.clone()
    };
    let set = OutputLevels { overall: -6.0, channels: [(2, -20.0)].into() };
    session.set_settings(with(&set, &session), &mut Vec::new()).unwrap();
    let before = stored();
    assert_eq!(before.levels, set);
    let levels = OutputLevels { overall: -30.0, ..set.clone() };
    let routing = [(Bus::MAIN.to_owned(), Vec::new())].into();
    session.hear_matrix(Some(OutputMatrix { routing, levels }));
    // Something else is stored meanwhile.
    session.set_audio_dir(Some(dir.clone()));
    assert_eq!(stored(), before);
    assert!(before.is_of(&session.settings));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        for levels in [
            OutputLevels { overall: db, ..OutputLevels::default() },
            OutputLevels { overall: 0.0, channels: [(2, db)].into() },
        ] {
            let result = session.set_settings(with(&levels, &session), &mut Vec::new());
            assert_eq!(result, Err(refused.clone().into()));
        }
    }
    let none = OutputLevels { overall: 0.0, channels: [(0, 1.0)].into() };
    let result = session.set_settings(with(&none, &session), &mut Vec::new());
    assert_eq!(result, Err(AppError::ChannelsFromOne.into()));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn crosspoints_must_exist_when_they_are_set() {
    let dir = tempdir("crosspoints");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    session.settings.channels = Some(2);
    let mut set = |change: &dyn Fn(&mut LocalSettings)| {
        let mut settings = session.settings.clone();
        change(&mut settings);
        let mut notices = Vec::new();
        session.set_settings(settings, &mut notices)?;
        assert_eq!(session.runner.settings().output_routing, session.settings.output_routing);
        Ok::<_, Error>(notices)
    };
    let route = |channel, db| Route { side: BusSide::Left, channel, level_db: db };
    let main = |routes: Vec<Route>| {
        move |settings: &mut LocalSettings| {
            settings.output_routing.insert(Bus::MAIN.into(), routes.clone());
        }
    };
    assert_eq!(set(&main(vec![route(2, -6.0)])), Ok(vec![]));
    assert_eq!(set(&main(vec![route(1, 0.0), route(3, SILENCE_DB)])), Ok(vec![]), "silent, so not used");
    assert_eq!(set(&main(vec![])), Ok(vec![]), "nowhere, on purpose");
    let missing = |missing: &[usize]| AppError::ChannelsMissing {
        bus: Some("Main".into()),
        missing: missing.to_vec(),
        name: jq_audio::SILENT_DEVICE.into(),
        limit: 2,
        set: true,
    };
    assert_eq!(
        set(&main(vec![route(4, 0.0), route(1, 0.0), route(3, -20.0), route(4, 1.0)])),
        Err(missing(&[3, 4]).into())
    );
    assert_eq!(set(&main(vec![route(0, 0.0)])), Err(AppError::ChannelsFromOne.into()));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        assert_eq!(set(&main(vec![route(1, db)])), Err(refused.into()), "{db}");
    }
    // Set for a bigger device: it stays, and what is silent is named.
    session.settings.output_routing.insert(Bus::MAIN.into(), vec![route(1, 0.0), route(8, 0.0)]);
    let mut notices = Vec::new();
    let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    let expected = Notice::BusChannels { bus: Some("Main".into()), missing: vec![8], channels: 2 };
    assert_eq!(notices, [expected]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_explicit_save_comes_after_a_queued_autosave() {
    let dir = tempdir("save-order");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let autosave = session.file.autosave_path();
    let release = writer.hold();
    edit_and_autosave(&mut session, "Neu");
    assert!(!autosave.exists(), "queued, not written yet");
    // Queued behind the autosave, which it removes.
    let (reply, answer) = mpsc::channel();
    session.save(reply);
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert!(!autosave.exists(), "the older autosave did not land after the save");
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Neu");
    assert!(!session.close_check(Instant::now()).dirty);

    // Leaving without saving removes an autosave still queued as well.
    edit_and_autosave(&mut session, "Verworfen");
    let (reply, gone) = mpsc::channel();
    session.discard_autosave(Some(reply));
    gone.recv().unwrap().unwrap();
    assert!(!autosave.exists());

    // Reopening reads back what is still queued: the autosave is offered.
    let release = writer.hold();
    edit_and_autosave(&mut session, "Absturz");
    drop(session);
    drop(release);
    let reopened = open_session(&dir, &writer);
    assert_eq!(reopened.recovery.as_ref().map(|(show, _)| show.name.as_str()), Some("Absturz"));
    assert!(notices.try_iter().next().is_none());
    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn edits_while_a_save_is_under_way_stay_unsaved() {
    let dir = tempdir("save-edit");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let autosave = session.file.autosave_path();
    let release = writer.hold();
    session.rename("Saved").unwrap();
    let (reply, answer) = mpsc::channel();
    session.save(reply);
    assert!(session.collect_saves(&mut Vec::new()).is_empty() && answer.try_recv().is_err());
    assert!(session.editor.is_dirty(), "not saved before it is on disk");
    // Edited, and autosaved behind the save.
    edit_and_autosave(&mut session, "Newer");
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert!(session.editor.is_dirty());
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Saved");
    let kept = std::fs::read_to_string(&autosave).unwrap();
    assert!(kept.contains("Newer"), "the save did not take the newer autosave with it: {kept}");
    // Back to what was written: nothing is unsaved.
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(!session.editor.is_dirty());

    // Two saves in a row end in their order.
    let release = writer.hold();
    let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
    session.rename("First").unwrap();
    session.save(first);
    session.rename("Second").unwrap();
    session.save(second);
    drop(release);
    saved(&mut session, &writer, &one).unwrap();
    two.try_recv().unwrap().unwrap();
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Second");
    assert!(!session.editor.is_dirty() && !autosave.exists() && !session.is_saving());
    assert!(notices.try_iter().next().is_none());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A show as 0.10 wrote it, and where the copy of it goes that is kept next to `Show.jqshow`.
const OLD_SHOW: &str = include_str!("../../../jq-show/src/migrate/fixtures/format-1.jqshow");
const OLD_COPY: &str = "Show.format-1.jqshow.bak";

/// The show files in `dir`: names and contents, without the media folder and the settings.
fn show_files(dir: &Path) -> BTreeMap<String, String> {
    let files = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
    files
        .filter(|path| path.is_file() && !path.ends_with("settings.json"))
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect()
}

/// Opens [`OLD_SHOW`], converted, which is told and changes nothing on disk.
fn open_old_show(dir: &Path, writer: &Writer) -> Session {
    let mut notices = Vec::new();
    let session = open_session_with(dir, writer, Libraries::bundled(), &mut notices);
    assert!(notices.contains(&Notice::ShowConverted), "{notices:?}");
    assert_eq!(show_files(dir)["Show.jqshow"], OLD_SHOW);
    assert!(session.view().dirty && session.close_check(Instant::now()).dirty, "counts as unsaved");
    session
}

#[test]
fn a_converted_show_is_unsaved_until_a_save_that_keeps_the_original() {
    let dir = tempdir("converted");
    let (writer, notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    let now = Instant::now();
    session.autosave_tick(now);
    session.autosave_tick(now + AUTOSAVE_DELAY * 2);
    writer.flush_all();
    assert_eq!(show_files(&dir).len(), 1, "not edited, no autosave");

    // Whatever is undone, it is not what the file holds.
    session.rename("Edited").unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.is_dirty() && !session.editor.is_edited());
    let revision = session.editor.revision();
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.revision(), revision, "nothing to revert: no step");
    session.rename("Edited").unwrap();
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.show().name, "Old show");
    assert!(session.editor.is_dirty());

    // Two saves in a row keep it once.
    let release = writer.hold();
    let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
    session.save(first);
    session.rename("Saved").unwrap();
    session.save(second);
    drop(release);
    saved(&mut session, &writer, &one).unwrap();
    two.try_recv().unwrap().unwrap();
    assert!(!session.editor.is_dirty() && session.file.converted.is_none());
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
    assert_eq!(files[OLD_COPY], OLD_SHOW);
    session.rename("Again").unwrap();
    save(&mut session, &writer).unwrap();
    assert_eq!(show_files(&dir).len(), 2);
    assert!(notices.try_iter().next().is_none());
    drop(session);

    let mut told = Vec::new();
    let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut told);
    assert!(!told.contains(&Notice::ShowConverted) && !session.editor.is_dirty());
    assert_eq!(session.editor.show().name, "Again");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_is_not_saved_without_a_copy_of_the_original() {
    let dir = tempdir("converted-refused");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    // As long as names can be; that of the copy is too long.
    let path = dir.join(format!("{}.jqshow", "x".repeat(245)));
    std::fs::rename(dir.join("Show.jqshow"), &path).unwrap();
    session.file.path.clone_from(&path);
    let refused = save(&mut session, &writer);
    assert!(matches!(refused, Err(Error::Show(ShowError::OriginalNotKept { .. }))), "{refused:?}");
    assert!(session.editor.is_dirty() && session.file.converted.is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD_SHOW);
    assert_eq!(show_files(&dir).len(), 1);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_saved_as_another_leaves_the_original_alone() {
    let dir = tempdir("converted-save-as");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    let prepared = Prepared {
        path: dir.join("Copy.jqshow"),
        media_root: "media".into(),
        created: None,
        copied: None,
        warnings: Vec::new(),
    };
    save_as(&mut session, &writer, prepared).unwrap();
    assert!(!session.editor.is_dirty());
    save(&mut session, &writer).unwrap();
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), ["Copy.jqshow", "Show.jqshow"]);
    assert_eq!(files["Show.jqshow"], OLD_SHOW);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_is_recovered_from_an_autosave_of_either_format() {
    let dir = tempdir("converted-recover");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    // File times can be coarse; make the autosaves clearly newer.
    std::thread::sleep(Duration::from_millis(20));
    let autosave = dir.join("Show.jqshow.autosave");
    std::fs::write(&autosave, OLD_SHOW.replace("Old show", "Crashed in 0.10")).unwrap();
    let mut session = open_old_show(&dir, &writer);
    session.recover(true, &mut Vec::new());
    assert_eq!(session.editor.show().name, "Crashed in 0.10");
    edit_and_autosave(&mut session, "Crashed again");
    drop(session);

    let mut session = open_old_show(&dir, &writer);
    assert!(std::fs::read_to_string(&autosave).unwrap().contains("\"version\": 7"));
    session.recover(true, &mut Vec::new());
    assert_eq!(session.editor.show().name, "Crashed again");
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.is_dirty(), "as opened, but not in the file");
    edit(&mut session, EditOp::Redo).unwrap();
    save(&mut session, &writer).unwrap();
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
    assert_eq!(files[OLD_COPY], OLD_SHOW);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_save_is_told_and_autosaved() {
    let dir = tempdir("save-failed");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (path, autosave) = (session.file.path.clone(), session.file.autosave_path());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    session.rename("Unsaved").unwrap();
    assert!(matches!(save(&mut session, &writer), Err(Error::Show(ShowError::FileIo { .. }))));
    assert!(session.editor.is_dirty());
    let now = Instant::now();
    session.autosave_tick(now);
    session.autosave_tick(now + AUTOSAVE_DELAY * 2);
    writer.flush_all();
    assert!(std::fs::read_to_string(&autosave).unwrap().contains("Unsaved"));

    // Told also if the show is left meanwhile.
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save(reply);
    drop(session);
    drop(release);
    assert!(answer.recv().unwrap().is_err());
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A cue started while the new show is written goes on in the old one: the media folder cannot change under it.
#[test]
fn a_go_during_save_as_is_not_held_up_and_the_old_show_stays() {
    let dir = tempdir("save-as-go");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let wait = add_wait(&mut session);
    add_wait(&mut session);
    let target = dir.join("Copy");
    let prepared = || {
        std::fs::create_dir_all(&target).unwrap();
        Prepared {
            path: target.join("Copy.jqshow"),
            media_root: "media".into(),
            created: Some(target.clone()),
            copied: None,
            warnings: Vec::new(),
        }
    };
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save_as(prepared(), SaveAsOptions::default(), reply);
    assert!(session.is_saving_as());
    session.runner.handle(jq_core::Action::SetPlayhead(wait), Instant::now());
    session.runner.handle(jq_core::Action::Go, Instant::now());
    drop(release);
    let result = saved(&mut session, &writer, &answer);
    assert!(matches!(result, Err(Error::App(AppError::SaveAsBusyCue))), "{result:?}");
    writer.flush_all();
    assert_eq!(session.file.path, dir.join("Show.jqshow"));
    assert!(!target.exists() && session.editor.is_dirty() && !session.is_saving());

    // Edits made meanwhile are unsaved in the new show.
    session.runner.handle(jq_core::Action::Panic, Instant::now());
    session.runner.tick(Instant::now() + Duration::from_secs(60));
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save_as(prepared(), SaveAsOptions::default(), reply);
    add_wait(&mut session);
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert_eq!(session.file.path, target.join("Copy.jqshow"));
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.cues.len(), 2);
    assert!(session.editor.is_dirty());
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(!session.editor.is_dirty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn what_edits_change_about_files_is_looked_up_in_the_background() {
    let dir = tempdir("background-check");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = dir.join("media");
    std::fs::write(media.join("Wind.wav"), b"x").unwrap();
    let mut ids = Vec::new();
    for file in ["Wind.wav", "gone.wav"] {
        let cue = Cue::new(CueKind::Sound(SoundCue::new(file)));
        ids.push(cue.id);
        session.editor.change(|show| show.cues.push(cue));
    }
    let mut notices = Vec::new();
    session.show_changed();
    let missing = |session: &Session| {
        let view = session.view();
        ids.iter().filter(|id| view.cue_info[id].missing).copied().collect::<Vec<_>>()
    };
    assert!(missing(&session).is_empty(), "not looked yet");
    tick_until(&mut session, &mut notices, |s| !missing(s).is_empty());
    assert_eq!(missing(&session), [ids[1]]);
    tick_until(&mut session, &mut notices, |s| s.media.values().all(|m| !m.probing));
    assert!(notices.is_empty(), "an edit is no change on disk: {notices:?}");

    // The folder going away and coming back.
    assert!(session.view().media_dir_exists);
    std::fs::remove_dir_all(&media).unwrap();
    tick_until(&mut session, &mut notices, |s| !s.view().media_dir_exists && missing(s).len() == 2);
    assert!(notices.contains(&Notice::FileNowMissing { file: "Wind.wav".into() }), "{notices:?}");
    std::fs::create_dir(&media).unwrap();
    std::fs::write(media.join("Wind.wav"), b"x").unwrap();
    tick_until(&mut session, &mut notices, |s| s.view().media_dir_exists && missing(s) == [ids[1]]);
    assert!(notices.contains(&Notice::FileBack { file: "Wind.wav".into() }), "{notices:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_restored_autosave_brings_its_media_folder() {
    let dir = tempdir("recover-media");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let sounds = dir.join("sounds");
    std::fs::create_dir(&sounds).unwrap();
    std::fs::write(sounds.join("a.wav"), b"x").unwrap();
    session.set_media_dir(sounds.clone()).unwrap();
    let import = Import { copy_outside: false, ..Import::default() };
    let add = EditOp::AddSounds { paths: vec![sounds.join("a.wav")], index: None, import, group: None };
    edit(&mut session, add).unwrap();
    // File times can be coarse; make the autosave clearly newer.
    std::thread::sleep(Duration::from_millis(20));
    edit_and_autosave(&mut session, "Absturz");
    drop(session);

    let mut session = open_session(&dir, &writer);
    session.recover(true, &mut Vec::new());
    assert_eq!(session.media_dir(), sounds);
    assert!(session.issues.is_empty(), "its file is there: {:?}", session.issues);
    let cue = session.editor.show().cues[0].id;
    assert_eq!(session.runner.preview_sound(cue).unwrap().path, sounds.join("a.wav"), "playback too");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What is on disk still needs its files if saving the show without them
/// failed.
#[test]
fn a_failed_save_keeps_the_saved_shows_files_in_use() {
    let dir = tempdir("failed-save");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let id = cue.id;
    session.editor.change(|show| show.cues.push(cue));
    save(&mut session, &writer).unwrap();
    edit(&mut session, EditOp::Delete { ids: vec![id] }).unwrap();
    let path = session.file.path.clone();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(save(&mut session, &writer).is_err());
    assert_eq!(session.file.show.cues.len(), 1, "as last saved");
    assert!(session.editor.is_dirty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn show_mode_ends_learning_a_cues_midi_control() {
    let dir = tempdir("learning");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = add_wait(&mut session);
    session.learning = Some(LearnTarget::Cue { cue });
    session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert_eq!(session.learning, None, "the next control pressed acts");
    // A global action can be learned in show mode too.
    session.learning = Some(LearnTarget::Action { action: ControlAction::Go });
    session.set_show_mode(false, &mut Vec::new()).unwrap();
    session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert!(session.learning.is_some());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn midi_on_the_selected_cue_goes_to_the_ui() {
    let dir = tempdir("midi-selected");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    midi::learn(&mut session.settings.midi, ControlAction::FadeCue, note);
    let mut for_ui = Vec::new();
    session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut for_ui);
    session.handle_midi(&[0x80, 60, 0], &mut Vec::new(), &mut for_ui);
    assert_eq!(for_ui, [ControlAction::FadeCue], "once, when pressed");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What a MIDI control or an OSC button started is released when it is let go of, whatever it is for by then.
#[test]
fn letting_go_releases_what_the_press_started() {
    let dir = tempdir("held");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_wait(&mut session);
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    let mut cue = session.editor.show().cue(id).unwrap().clone();
    (cue.release_trigger, cue.second_trigger, cue.midi_trigger) = (true, SecondTrigger::Stop, Some(note));
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue.clone()) }).unwrap();
    let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![id] };
    edit(&mut session, EditOp::Board(links)).unwrap();
    let midi = |session: &mut Session, message: [u8; 3]| {
        session.handle_midi(&message, &mut Vec::new(), &mut Vec::new());
        session.runner.running_roots()
    };
    assert_eq!(midi(&mut session, [0x90, 60, 100]), [id]);
    cue.midi_trigger = None;
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    assert!(midi(&mut session, [0x80, 60, 0]).is_empty(), "though the note is no trigger any more");
    let press = |session: &mut Session, down: i32| {
        let messages = osc::decode_text(format!("/board/press/1/1 {down}").as_bytes());
        session.handle_osc(messages, &mut Vec::new(), &mut Vec::new());
        session.runner.running_roots()
    };
    assert_eq!(press(&mut session, 1), [id]);
    assert!(press(&mut session, 0).is_empty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Toggling the pause of several cues makes them alike, instead of swapping which of them is paused.
#[test]
fn toggling_the_pause_of_several_cues_makes_them_alike() {
    use jq_core::Action;
    let dir = tempdir("pause-alike");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
    let now = Instant::now();
    cues.iter().for_each(|cue| session.act(Action::StartCue(*cue), now));
    session.act(Action::PauseCue(cues[0]), now);
    let toggle = |session: &mut Session| {
        session.act_all(cues.iter().map(|cue| Action::TogglePauseCue(*cue)).collect(), now);
        cues.iter().map(|cue| session.runner.toggling_pauses(&[*cue])).collect::<Vec<_>>()
    };
    assert_eq!(toggle(&mut session), [false, false], "one still ran: both paused");
    assert_eq!(toggle(&mut session), [true, true], "both resumed");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn osc_on_the_selected_cues_goes_to_the_ui_and_comes_back() {
    let dir = tempdir("osc-selected");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..3).map(|_| add_wait(&mut session)).collect();
    let sent = |address: &str| vec![(address.to_owned(), Vec::new())];
    let (mut notices, mut for_ui) = (Vec::new(), Vec::new());
    session.handle_osc(sent("/cue/selected/start"), &mut notices, &mut for_ui);
    assert!(session.runner.running_roots().is_empty(), "not known here");
    let message = for_ui.pop().expect("left to the UI");
    let mut selected = vec![cues[0], cues[2]];
    session.osc_message(message, Some(&selected), &mut notices, &mut for_ui);
    let mut running = session.runner.running_roots();
    running.sort();
    selected.sort();
    assert_eq!(running, selected);
    session.handle_osc(sent("/cue/running/stop"), &mut notices, &mut for_ui);
    assert!(session.runner.running_roots().is_empty());
    assert!(for_ui.is_empty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Arming by OSC edits the show: several cues as one undo step, and nothing in show mode.
#[test]
fn osc_arms_and_disarms_cues() {
    let dir = tempdir("osc-armed");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
    let toggle = |session: &mut Session| {
        let message = ("/cue/*/armed/toggle".to_owned(), Vec::new());
        session.handle_osc(vec![message], &mut Vec::new(), &mut Vec::new())
    };
    let disarmed = |session: &Session| {
        cues.iter().map(|&id| session.editor.show().cue(id).unwrap().disarmed).collect::<Vec<_>>()
    };
    assert!(toggle(&mut session));
    assert_eq!(disarmed(&session), [true, true]);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(disarmed(&session), [false, false], "one step");
    let one = session.editor.show().cue(cues[1]).unwrap().clone();
    edit(&mut session, EditOp::UpdateCues { cues: vec![Cue { disarmed: true, ..one }] }).unwrap();
    assert!(toggle(&mut session));
    assert_eq!(disarmed(&session), [false, false], "where they differ all are armed");
    session.settings.show_mode = true;
    assert!(!toggle(&mut session));
    assert_eq!(disarmed(&session), [false, false]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_file_copied_in_during_show_mode_is_locked_too() {
    let dir = tempdir("lock-copied");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let picked = dir.join("picked.wav");
    std::fs::write(&picked, b"x").unwrap();
    let import = Import { copy_outside: true, ..Import::default() };
    edit(&mut session, EditOp::AddSounds { paths: vec![picked], index: None, import, group: None }).unwrap();
    // Show mode as it began before the copy was there.
    session.settings.show_mode = true;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session.copies.is_empty() {
        assert!(Instant::now() < deadline, "not copied in time");
        std::thread::sleep(Duration::from_millis(5));
        session.media_tick(&mut Vec::new());
    }
    let copied = session.media_dir().join("picked.wav");
    assert!(std::fs::write(&copied, b"y").is_err(), "held like the others");
    session.set_show_mode(false, &mut Vec::new()).unwrap();
    std::fs::write(&copied, b"y").unwrap();
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn missing_files_found_during_show_mode_are_taken_once_it_ends() {
    let dir = tempdir("search-show-mode");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let sounds = dir.join("sounds");
    std::fs::create_dir(&sounds).unwrap();
    std::fs::write(sounds.join("a.wav"), b"a").unwrap();
    session.editor.change(|show| show.cues.push(Cue::new(CueKind::Sound(SoundCue::new("gone/a.wav")))));
    let file = |session: &Session| match &session.editor.show().cues[0].kind {
        CueKind::Sound(s) => s.file.clone(),
        _ => unreachable!(),
    };
    let mut notices = Vec::new();
    session.edit(EditOp::Relink { dir: sounds, copy_outside: false }, &mut notices).unwrap();
    session.set_show_mode(true, &mut notices).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.searching() {
        assert!(Instant::now() < deadline);
        session.media_tick(&mut notices);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(file(&session), "gone/a.wav", "show mode changes no cue");
    session.set_show_mode(false, &mut notices).unwrap();
    assert!(file(&session).ends_with("sounds/a.wav"), "{}", file(&session));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(file(&session), "gone/a.wav", "one undo step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scene_markers_stay_in_the_main_list_and_drop_what_plays() {
    let mut marker = Cue::new(CueKind::Scene(SceneCue {}));
    marker.follow = Follow::new(FollowWhen::Start);
    marker.pre_wait = 2.0;
    marker.hotkey = Some(Chord::new("KeyA", "a"));
    marker.repeat = Repeat::Forever;
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![marker.clone()], ..GroupCue::default() }));
    let show = Show { cues: vec![marker.clone()], ..Show::default() };
    let mut cue = marker.clone();
    check_scene(&show, &mut cue).unwrap();
    assert_eq!(
        (cue.follow, cue.pre_wait, cue.hotkey, cue.repeat),
        (Follow::default(), 0.0, None, Repeat::Off)
    );
    let show = Show { cues: vec![group], ..Show::default() };
    assert_eq!(check_scene(&show, &mut marker.clone()), Err(AppError::SceneMainOnly.into()));
}

#[test]
fn relinking_media_path_replaces_all_cue_uses() {
    let quieter = jq_show::ItemOverrides { gain_db: -6.0, ..Default::default() };
    let sound =
        Cue::new(CueKind::Sound(SoundCue { normalize_db: Some(1.0), ..SoundCue::new("missing.wav") }));
    let mut list = PlaylistCue::new(vec!["missing.wav".into(), "missing.wav".into(), "other.wav".into()]);
    list.items.iter_mut().zip([2.0, 2.0, 3.0]).for_each(|(item, db)| item.normalize_db = Some(db));
    list.items[1].overrides = quieter;
    let playlist = Cue::new(CueKind::Playlist(list));
    let mut group = Cue::new(CueKind::Group(GroupCue {
        cues: vec![sound.clone(), playlist.clone()],
        ..GroupCue::default()
    }));

    assert_eq!(media_users([&group], "missing.wav"), [sound.id, playlist.id]);

    replace_media_path(&mut group, "missing.wav", "replacement.wav", true);
    let CueKind::Group(group) = group.kind else { panic!("expected group") };
    let CueKind::Sound(sound) = &group.cues[0].kind else { panic!("expected sound cue") };
    assert_eq!(sound.file, "replacement.wav");
    assert_eq!(sound.normalize_db, None);
    let CueKind::Playlist(playlist) = &group.cues[1].kind else { panic!("expected playlist cue") };
    let items: Vec<_> =
        playlist.items.iter().map(|item| (item.file.as_str(), item.normalize_db, item.overrides)).collect();
    let none = jq_show::ItemOverrides::default();
    assert_eq!(
        items,
        [("replacement.wav", None, none), ("replacement.wav", None, quieter), ("other.wav", Some(3.0), none)],
        "the entries keep their overrides"
    );
}

#[test]
fn triggers_are_checked_against_fixed_and_global_keys() {
    let settings = LocalSettings::default();
    let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let inner = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    let show = Show { cues: vec![cue.clone(), group], ..Show::default() };
    let check = |mut cue: Cue| check_triggers(&show, &settings, &mut cue).map(|()| cue);

    cue.hotkey = Some(Chord::new("Space", " ").ctrl());
    assert!(check(cue.clone()).is_ok(), "Ctrl+Space is free");
    cue.hotkey = Some(Chord::new("Space", " "));
    assert_eq!(
        check(cue.clone()).unwrap_err(),
        AppError::HotkeyGlobal { key: Chord::new("Space", " "), action: ControlAction::Go }.into()
    );
    cue.hotkey = Some(Chord::new("KeyY", "z").ctrl());
    assert!(check(cue.clone()).is_err(), "Ctrl+Z (QWERTZ) undoes");
    cue.hotkey = Some(Chord::new("", ""));
    assert_eq!(check(cue.clone()).unwrap().hotkey, None, "an empty key is none");
    let mut nested = inner.clone();
    nested.hotkey = Some(Chord::new("F5", ""));
    assert!(check(nested).is_err(), "main list only");

    // A trigger bound globally is refused, and a problem once the binding comes later.
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    cue.hotkey = Some(Chord::new("F5", ""));
    cue.midi_trigger = Some(note);
    assert!(check(cue.clone()).is_ok());
    assert_eq!(trigger_problems(&show, &settings, &cue), []);
    let mut bound = settings.clone();
    midi::learn(&mut bound.midi, ControlAction::Go, note);
    bound.keys.push(keys::KeyBinding { chord: Chord::new("F5", ""), action: ControlAction::StopAll });
    assert_eq!(
        trigger_problems(&show, &bound, &cue),
        [
            CueProblem::HotkeyTakenGlobally { key: Chord::new("F5", ""), action: ControlAction::StopAll },
            CueProblem::MidiTakenGlobally { action: ControlAction::Go },
        ]
    );
    cue.release_trigger = true;
    assert_eq!(trigger_problems(&show, &settings, &cue), [CueProblem::ReleaseIgnored]);
    cue.hotkey = Some(Chord::new("", "ab"));
    assert_eq!(trigger_problems(&show, &settings, &cue)[0], CueProblem::HotkeyNoKey);
}

#[test]
fn normalization_sets_measured_offsets() {
    let sound = |file: &str, db: Option<f64>| {
        Cue::new(CueKind::Sound(SoundCue { normalize_db: db, ..SoundCue::new(file) }))
    };
    let (fresh, done, silent, pending) =
        (sound("a.wav", None), sound("a.wav", Some(-2.0)), sound("s.wav", None), sound("p.wav", None));
    let mut playlist = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    playlist.items[1].normalize_db = Some(1.0);
    let list = Cue::new(CueKind::Playlist(playlist));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![pending], ..GroupCue::default() }));
    let ids = [fresh.id, done.id, silent.id, list.id, group.id];
    let show = Show { cues: vec![fresh, done, silent, list, group], ..Show::default() };
    let offset = |file: &str| match file {
        "a.wav" => Some(Some(-4.0)),
        "b.wav" => Some(Some(3.0)),
        "s.wav" => Some(None),
        _ => None,
    };

    let (changes, waiting) = normalization(&show, &ids, false, offset);
    let changed: Vec<(CueId, &str, f64)> = changes.iter().map(|(id, f, db)| (*id, f.as_str(), *db)).collect();
    assert_eq!(
        changed,
        [(ids[0], "a.wav", -4.0), (ids[1], "a.wav", -4.0), (ids[3], "a.wav", -4.0), (ids[3], "b.wav", 3.0)]
    );
    assert_eq!(waiting, 1, "the group's cue is not measured yet");

    // Automatic: only what has no offset yet.
    let (changes, _) = normalization(&show, &ids, true, offset);
    let changed: Vec<(CueId, &str)> = changes.iter().map(|(id, f, _)| (*id, f.as_str())).collect();
    assert_eq!(changed, [(ids[0], "a.wav"), (ids[3], "a.wav")]);
}

#[test]
fn go_to_targets_stay_at_the_top_level_and_may_go_missing() {
    let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let inner_id = inner.id;
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() }));
    let group_id = group.id;
    let show = Show { cues: vec![group], ..Show::default() };
    let go_to = |target| Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: false }));
    assert!(check_go_to(&show, &go_to(group_id)).is_ok());
    assert!(check_go_to(&show, &go_to(inner_id)).is_err());
    let gone = CueId::new();
    assert!(check_go_to(&show, &go_to(gone)).is_ok(), "deleted meanwhile");
    assert!(!target_missing(&show, &go_to(group_id)));
    assert!(target_missing(&show, &go_to(inner_id)) && target_missing(&show, &go_to(gone)));

    let mut exit = Cue::new(CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![group_id])));
    exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(inner_id) });
    assert!(!target_missing(&show, &exit));
    exit.follow.when = FollowWhen::LoopExit { of: Some(gone) };
    assert!(target_missing(&show, &exit));
}

#[test]
fn control_cues_without_a_target_count_as_missing() {
    let mut show = Show::default();
    let empty = Cue::new(CueKind::control(ControlKind::Pan, Targets::Cues(vec![])));
    assert!(target_missing(&show, &empty));
    let previous = Cue::new(CueKind::control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous)));
    assert!(!target_missing(&show, &previous));
    let mut watch = Cue::new(CueKind::control(ControlKind::Stopwatch, Targets::Cues(vec![])));
    assert!(!target_missing(&show, &watch), "none chosen yet is no missing one");
    if let CueKind::Stopwatch(w) = &mut watch.kind {
        w.stopwatch = Some("w".into());
    }
    assert!(target_missing(&show, &watch));
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    assert!(!target_missing(&show, &watch));
}

/// How problems name a cue with a number and no title.
fn number(number: &str) -> CueName {
    CueName { number: number.into(), title: String::new() }
}

#[test]
fn a_start_from_past_the_end_is_a_problem() {
    let mut sound = Cue::new(CueKind::Sound(SoundCue { start: 1.0, ..SoundCue::new("kurz.wav") }));
    sound.number = "1".into();
    let mut cut = Cue::new(CueKind::Sound(SoundCue { end: Some(4.0), ..SoundCue::new("lang.wav") }));
    cut.number = "2".into();
    let mut wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    wait.number = "3".into();
    let ids = vec![sound.id, cut.id, wait.id];
    let start = |from: f64, targets: Targets| {
        let mut c = Cue::new(CueKind::control(ControlKind::StartStop, targets));
        if let CueKind::StartStop(s) = &mut c.kind {
            s.from = Some(from);
        }
        c
    };
    let show = Show { cues: vec![sound, cut, wait], ..Show::default() };
    let length = |file: &String| Some(if file == "kurz.wav" { 2.2 } else { 300.0 });
    assert_eq!(
        start_from_problems(&show, &start(3.0, Targets::Cues(ids.clone())), length),
        [
            CueProblem::StartFromAfterEnd { time: 3.0, cue: number("1"), end: 2.2 },
            CueProblem::StartFromSoundOnly { cue: number("3") },
        ]
    );
    assert_eq!(
        start_from_problems(&show, &start(5.0, Targets::Cues(ids.clone())), length)[1],
        CueProblem::StartFromAfterEnd { time: 5.0, cue: number("2"), end: 4.0 },
        "its own end, not the file's"
    );
    assert_eq!(
        start_from_problems(&show, &start(0.5, Targets::Cues(vec![ids[0]])), length),
        [CueProblem::StartFromBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
    );
    assert!(start_from_problems(&show, &start(1.5, Targets::Cues(vec![ids[0]])), length).is_empty());
    assert!(
        start_from_problems(&show, &start(9.0, Targets::Cues(vec![ids[0]])), |_| None).is_empty(),
        "length not known yet"
    );
}

#[test]
fn unusable_targets_are_problems() {
    let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let sound_id = sound.id;
    let control = |kind, targets| Cue::new(CueKind::control(kind, targets));
    let mut show = Show { cues: vec![sound], ..Show::default() };
    let check = |show: &Show, cue: &Cue| target_problems(show, cue);
    let first = control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous));
    assert_eq!(check(&show, &first), [CueProblem::NoPrevious]);
    assert!(check(&show, &control(ControlKind::Pan, Targets::Cues(vec![]))).is_empty());
    let gone = CueId::new();
    assert_eq!(
        check(&show, &control(ControlKind::Pan, Targets::Cues(vec![gone]))),
        [CueProblem::TargetDeleted]
    );
    assert_eq!(
        check(&show, &control(ControlKind::Pan, Targets::Cues(vec![sound_id, gone]))),
        [CueProblem::TargetsDeleted { gone: 1, total: 2 }]
    );
    assert!(check(&show, &control(ControlKind::Pan, Targets::All(jq_show::AllKeyword::All))).is_empty());
    assert_eq!(
        check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "weg".into() })),
        [CueProblem::BusMissing { bus: "weg".into() }]
    );
    assert!(check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "main".into() })).is_empty());
    let fader = |bus: &str| control(ControlKind::Volume, Targets::BusFader { bus_fader: bus.into() });
    assert_eq!(check(&show, &fader("weg")), [CueProblem::BusMissing { bus: "weg".into() }]);
    assert!(check(&show, &fader("main")).is_empty() && !target_missing(&show, &fader("main")));
    let mut start_all = control(ControlKind::StartStop, Targets::All(jq_show::AllKeyword::All));
    assert_eq!(check(&show, &start_all), [CueProblem::StartNeedsChosen]);
    if let CueKind::StartStop(s) = &mut start_all.kind {
        s.action = jq_show::StartStopAction::Stop;
    }
    assert!(check(&show, &start_all).is_empty(), "stopping all is fine");

    // Start cues starting themselves, directly or in a ring; a pre-wait breaks the ring.
    let mut own = control(ControlKind::StartStop, Targets::Cues(vec![]));
    if let CueKind::StartStop(s) = &mut own.kind {
        s.targets = Targets::Cues(vec![own.id]);
    }
    let mut a = control(ControlKind::StartStop, Targets::Cues(vec![]));
    let b = control(ControlKind::StartStop, Targets::Cues(vec![a.id]));
    if let CueKind::StartStop(s) = &mut a.kind {
        s.targets = Targets::Cues(vec![b.id]);
    }
    show.cues.extend([own.clone(), a.clone(), b]);
    let looping = CueProblem::StartsItself;
    assert_eq!(check(&show, &own), std::slice::from_ref(&looping));
    assert_eq!(check(&show, &a), [looping]);
    show.cues.last_mut().unwrap().pre_wait = 1.0;
    assert!(check(&show, &a).is_empty(), "b waits before it starts a again");
    let stopwatch = |watch: Option<&str>| {
        let mut c = control(ControlKind::Stopwatch, Targets::Cues(vec![]));
        if let CueKind::Stopwatch(w) = &mut c.kind {
            w.stopwatch = watch.map(Into::into);
        }
        c
    };
    assert_eq!(check(&show, &stopwatch(None)), [CueProblem::NoStopwatch]);
    assert_eq!(check(&show, &stopwatch(Some("weg"))), [CueProblem::StopwatchDeleted]);
}

/// With parts a sound cue lasts as long as they do; the file keeps its own length, and the loudest part
/// counts into the show's maximum.
#[test]
fn a_cue_with_parts_lasts_as_long_as_they_do() {
    let dir = tempdir("parts-length");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
    let mut cue = Cue::new(CueKind::Sound(SoundCue { parts, ..SoundCue::new("a.wav") }));
    cue.number = "1".into();
    let id = cue.id;
    let mut jump = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(vec![id])));
    if let CueKind::Position(p) = &mut jump.kind {
        p.to = PositionTo::Absolute { secs: 6.0 };
    }
    session.editor.change(|show| show.cues = vec![cue, jump.clone()]);
    session.media.insert("a.wav".into(), MediaFile { duration: Some(30.0), ..MediaFile::new(false) });
    let info = |session: &Session| session.cue_info(session.editor.show().cue(id).unwrap()).unwrap();
    let i = info(&session);
    assert_eq!((i.file_duration, i.cue_length, i.duration), (Some(30.0), Some(5.0), Some(5.0)));
    assert!(!i.level_capped);
    let problems = session.problems(session.editor.show().cue(jump.id).unwrap());
    assert_eq!(
        problems,
        [Problem::Cue(CueProblem::PositionAfterEnd { time: 6.0, cue: number("1"), end: 5.0 })],
        "past the end of the parts"
    );
    // Its loudest part at +12 dB: above the show's maximum of +6.
    session.editor.change(|show| {
        if let CueKind::Sound(s) = &mut show.cues[0].kind {
            s.parts[0] = s.parts[0].gain(12.0);
        }
    });
    assert!(info(&session).level_capped);
    drop(session);
    writer.flush_all();
    let _ = std::fs::remove_dir_all(dir);
}

/// The same for a playlist's items: each lasts as long as its parts from its start, its file keeps its length and
/// version, and its loudest part counts into the show's maximum.
#[test]
fn a_playlist_item_with_parts_lasts_as_long_as_they_do() {
    let dir = tempdir("item-parts-length");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let mut list = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    list.items[0].parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
    list.items[0].overrides.start = 1.0;
    list.gap = 0.5;
    let cue = Cue::new(CueKind::Playlist(list));
    let id = cue.id;
    session.editor.change(|show| show.cues = vec![cue]);
    let file = |duration, version| MediaFile { duration: Some(duration), version, ..MediaFile::new(false) };
    session.media.insert("a.wav".into(), file(30.0, 3));
    session.media.insert("b.wav".into(), file(2.0, 1));
    let info = |session: &Session| session.cue_info(session.editor.show().cue(id).unwrap()).unwrap();
    let i = info(&session);
    assert_eq!(i.duration, Some(4.0 + 0.5 + 2.0), "5 s of parts from 1 s on, the gap, the second file");
    assert_eq!((i.item_durations, i.item_versions), (vec![Some(30.0), Some(2.0)], vec![3, 1]));
    assert!(i.item_timing.iter().all(Vec::is_empty) && !i.level_capped);
    session.editor.change(|show| {
        if let CueKind::Playlist(p) = &mut show.cues[0].kind {
            p.items[0].parts[0] = p.items[0].parts[0].gain(12.0);
        }
    });
    assert!(info(&session).level_capped);
    drop(session);
    writer.flush_all();
    let _ = std::fs::remove_dir_all(dir);
}

fn live(number: &str, live: LiveCue) -> Cue {
    Cue { number: number.into(), ..Cue::new(CueKind::Live(live)) }
}

#[test]
fn a_new_live_cue_takes_the_only_input() {
    let dir = tempdir("add-live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let add = |session: &mut Session, inputs: &[&str]| {
        let inputs = inputs.iter().map(|id| Input::new(*id, *id)).collect();
        session.editor.change(|show| show.inputs = inputs);
        edit(session, EditOp::AddLive { index: None, group: None }).unwrap();
        let cue = session.editor.show().cues.last().unwrap();
        let CueKind::Live(live) = &cue.kind else { panic!("a live cue") };
        (cue.title.clone(), live.clone())
    };
    let title = t!("session.title.live");
    assert_eq!(add(&mut session, &[]), (title.clone(), LiveCue::new("")), "none to take");
    assert_eq!(add(&mut session, &["mic"]), (title.clone(), LiveCue::new("mic")));
    assert_eq!(add(&mut session, &["mic", "line"]), (title, LiveCue::new("")), "which is not known");
    // Into a group, and onto the soundboard.
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddLive { index: None, group: Some(group) }).unwrap();
    assert!(matches!(group_cues(&session, group)[0].kind, CueKind::Live(_)));
    let op = Box::new(EditOp::AddLive { index: None, group: None });
    edit(&mut session, EditOp::Board(BoardOp::Fill { page: None, cell: jq_show::Cell::new(0, 0), op }))
        .unwrap();
    let button = &session.editor.show().soundboard[0].buttons[0];
    assert!(matches!(&button.content, ButtonContent::Cue(cue) if matches!(cue.kind, CueKind::Live(_))));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A preset has no input: a cue made from it takes the show's only one, and one that is there keeps its own.
#[test]
fn a_live_cue_of_a_preset_plays_an_input_of_the_show() {
    let dir = tempdir("preset-live");
    let (writer, _) = Writer::spawn();
    let libraries = Libraries::load(Some(dir.join("libraries")), None, None);
    let mut session = open_session_with(&dir, &writer, libraries, &mut Vec::new());
    let inputs =
        |ids: &[&str]| EditOp::SetInputs { inputs: ids.iter().map(|id| Input::new(*id, *id)).collect() };
    edit(&mut session, inputs(&["mic"])).unwrap();
    edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let name = jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())]));
    let library = session.libraries.create(name, String::new()).unwrap();
    let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "Host" } })).unwrap();
    edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
    let input = |session: &Session, id: CueId| match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Live(live) => live.input.clone(),
        _ => panic!("a live cue"),
    };
    let add = |session: &mut Session| {
        let params = BTreeMap::new();
        let op = EditOp::AddPreset { library, preset: "host".into(), params, index: None, group: None };
        edit(session, op).unwrap();
        session.editor.show().cues.last().unwrap().id
    };
    let only = add(&mut session);
    assert_eq!(input(&session, only), "mic");
    edit(&mut session, inputs(&["mic", "line"])).unwrap();
    let open = add(&mut session);
    assert_eq!(input(&session, open), "", "which one is not known");
    for (id, own) in [(id, "mic"), (only, "mic"), (open, "")] {
        let reference = session.editor.show().cue(id).unwrap().preset.clone().unwrap();
        let state = session.preset_state(session.editor.show().cue(id).unwrap(), &reference);
        let PresetState::Linked { modified, .. } = state else { panic!("{state:?}") };
        assert!(modified.iter().all(|field| field == "title"), "{modified:?}");
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
        assert_eq!(input(&session, id), own);
    }
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What a device plays itself is rendered from a file.
#[test]
fn a_live_cue_is_no_preview_for_a_remote_device() {
    let dir = tempdir("remote-live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    assert!(matches!(session.remote_preview(id), Err(Error::App(AppError::PreviewNotSound))));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Rate, position and loops are a file's.
#[test]
fn a_live_cue_as_target_is_a_problem_of_what_it_does_not_have() {
    let cue = live("1", LiveCue { duration: Some(10.0), ..LiveCue::new("mic") });
    let id = cue.id;
    let show = Show { cues: vec![cue], ..Show::default() };
    let of = |kind| Cue::new(CueKind::control(kind, Targets::Cues(vec![id])));
    let target = [CueProblem::TargetLive { cue: number("1") }];
    for kind in [ControlKind::Rate, ControlKind::ExitLoop] {
        assert_eq!(target_problems(&show, &of(kind)), target, "{kind:?}");
    }
    for kind in [ControlKind::Volume, ControlKind::Pan, ControlKind::Pause, ControlKind::Position] {
        assert_eq!(target_problems(&show, &of(kind)), [], "{kind:?}");
    }
    assert_eq!(position_problems(&show, &of(ControlKind::Position), |_| None), target);
    let start = |from| {
        let mut cue = of(ControlKind::StartStop);
        let CueKind::StartStop(start) = &mut cue.kind else { unreachable!() };
        start.from = Some(from);
        start_from_problems(&show, &cue, |_| None)
    };
    assert_eq!(start(5.0), []);
    assert_eq!(start(10.0), [CueProblem::StartFromAfterEnd { time: 10.0, cue: number("1"), end: 10.0 }]);
}

#[test]
fn a_live_cue_tells_its_length_and_what_is_wrong_with_its_input() {
    let dir = tempdir("live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = LiveCue { duration: Some(10.0), volume_db: 40.0, ..LiveCue::new("mic") };
    session.editor.change(|show| show.cues = vec![live("1", cue)]);
    session.runner.set_show(session.editor.show().clone());
    let info = |session: &Session| session.cue_info(&session.editor.show().cues[0]).unwrap();
    let unknown = Problem::Value(ValueIssue::InputUnknown { input: "mic".into() });
    assert_eq!(info(&session).problems, [unknown], "said once");
    assert_eq!((info(&session).duration, info(&session).level_capped), (Some(10.0), true));
    session.editor.change(|show| show.inputs = vec![jq_show::Input::new("mic", "Lectern")]);
    session.runner.set_show(session.editor.show().clone());
    let why = InputProblem::NotAssigned;
    assert_eq!(info(&session).problems, [Problem::Cue(CueProblem::Input { input: "Lectern".into(), why })]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn position_jumps_that_cannot_be_made_are_problems() {
    let mut sound =
        Cue::new(CueKind::Sound(SoundCue { marks: vec![4.0, 8.0], start: 1.0, ..SoundCue::new("a.wav") }));
    sound.number = "1".into();
    let mut bare = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
    bare.number = "2".into();
    let mut list = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()])));
    list.number = "3".into();
    let ids = [sound.id, bare.id, list.id];
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![sound, bare, list], ..GroupCue::default() }));
    let group_id = group.id;
    let show = Show { cues: vec![group], ..Show::default() };
    let length = |_: &String| Some(30.0);
    let check = |to: PositionTo, targets: Vec<CueId>| {
        let mut c = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(targets)));
        if let CueKind::Position(p) = &mut c.kind {
            p.to = to;
        }
        position_problems(&show, &c, length)
    };
    assert_eq!(
        check(PositionTo::Absolute { secs: 99.0 }, vec![ids[0]]),
        [CueProblem::PositionAfterEnd { time: 99.0, cue: number("1"), end: 30.0 }]
    );
    assert_eq!(
        check(PositionTo::Absolute { secs: 0.5 }, vec![ids[0]]),
        [CueProblem::PositionBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
    );
    assert!(check(PositionTo::Absolute { secs: 10.0 }, vec![ids[0]]).is_empty());
    assert_eq!(
        check(PositionTo::Mark { index: 3 }, vec![ids[0]]),
        [CueProblem::MarkMissing { index: 3, cue: number("1"), count: 2 }]
    );
    assert!(check(PositionTo::Mark { index: 2 }, vec![ids[0]]).is_empty());
    assert_eq!(check(PositionTo::NextMark, vec![ids[1]]), [CueProblem::NoMarks { cue: number("2") }]);
    assert!(check(PositionTo::Relative { secs: 5.0 }, vec![ids[2]]).is_empty());
    let playlist = check(PositionTo::Absolute { secs: 5.0 }, vec![ids[2]]);
    assert_eq!(playlist, [CueProblem::PositionPlaylist { cue: number("3") }]);
    // A group as target: what is inside.
    assert_eq!(check(PositionTo::PreviousMark, vec![group_id]).len(), 2, "no marks on 2, playlist 3");
}

#[test]
fn repeat_is_blocked_for_endless_cues_that_ignore_a_go() {
    let mut cue = Cue::new(CueKind::Sound(SoundCue { loop_mode: Repeat::Forever, ..SoundCue::new("a.wav") }));
    cue.repeat = Repeat::Times(2);
    assert!(repeat_blocked(&cue));
    cue.second_trigger = SecondTrigger::Restart;
    assert!(!repeat_blocked(&cue));
}

#[test]
fn busses_in_use_and_main_stay() {
    let bus = |id: &str, name: &str| Bus::new(id, name);
    let mut show = Show::default();
    show.busses.push(bus("mon", "Monitor"));
    let mut cue = Cue::new(CueKind::Sound(SoundCue {
        busses: vec![BusSend::new("main"), BusSend::new("mon")],
        ..SoundCue::new("a.wav")
    }));
    cue.number = "3".into();
    show.cues.push(cue);

    let renamed = [bus("main", "Saal"), bus("mon", "Bühne"), bus("foyer", "Foyer")];
    assert!(check_busses(&show, &renamed).is_ok());
    assert_eq!(
        check_busses(&show, &[bus("main", "Main")]),
        Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("3") }.into())
    );
    // Also by a cue that acts on what goes to it, or fades it.
    for targets in [Targets::Bus { bus: "mon".into() }, Targets::BusFader { bus_fader: "mon".into() }] {
        let mut stop = Cue::new(CueKind::control(ControlKind::Volume, targets));
        stop.number = "4".into();
        let acting = Show { cues: vec![stop], ..show.clone() };
        assert_eq!(
            check_busses(&acting, &[bus("main", "Main")]),
            Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("4") }.into())
        );
    }
    // Or fades how loud others go to it, in a group too.
    let all = Targets::All(jq_show::AllKeyword::All);
    let mut fade = Cue::new(CueKind::control(ControlKind::Volume, all));
    fade.number = "5".into();
    let CueKind::Volume(volume) = &mut fade.kind else { unreachable!() };
    volume.set_action(jq_show::VolumeAction::FadeTo);
    volume.sends = vec![BusSend::new("mon")];
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![fade.clone()], ..GroupCue::default() }));
    for cue in [fade, group] {
        let fading = Show { cues: vec![cue], ..show.clone() };
        assert_eq!(
            check_busses(&fading, &[bus("main", "Main")]),
            Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("5") }.into())
        );
    }
    assert!(check_busses(&show, &[bus("mon", "Monitor")]).is_err(), "main stays");
    assert!(check_busses(&show, &[bus("main", "A"), bus("main", "B")]).is_err(), "unique");
    assert!(check_busses(&show, &[bus("main", " ")]).is_err(), "named");
}

#[test]
fn busses_have_a_limit_and_levels_within_theirs() {
    let busses = |count: usize| -> Vec<Bus> {
        let more = (1..count).map(|n| Bus::new(format!("b{n}"), format!("Bus {n}")));
        std::iter::once(Bus::new("main", "Main")).chain(more).collect()
    };
    let mut show = Show::default();
    let too_many = Err(AppError::TooManyBusses { max: MAX_BUSSES }.into());
    assert!(check_busses(&show, &busses(MAX_BUSSES)).is_ok());
    assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 1)), too_many);
    // A show that has more can be changed, but gets none.
    show.busses = busses(MAX_BUSSES + 2);
    assert!(check_busses(&show, &busses(MAX_BUSSES + 2)).is_ok());
    assert!(check_busses(&show, &busses(MAX_BUSSES + 1)).is_ok());
    assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 3)), too_many);

    let mut show = Show::default();
    let main = |level_db| [Bus { level_db, ..Bus::new("main", "Hall") }];
    for level in [6.0, 0.0, -70.0, SILENCE_DB] {
        assert!(check_busses(&show, &main(level)).is_ok(), "{level}");
    }
    let refused = Err(AppError::BusLevel { bus: "Hall".into(), min: SILENCE_DB, max: 6.0 }.into());
    for level in [6.1, -121.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(check_busses(&show, &main(level)), refused, "{level}");
    }
    // One read from the file stays until it is changed.
    show.busses[0].level_db = 9.0;
    assert!(check_busses(&show, &main(9.0)).is_ok());
    assert_eq!(check_busses(&show, &main(8.0)), refused);
    // However low the cues are kept, a bus can stand at 0 dB.
    show.level_limits = LevelLimits { min_db: -60.0, max_db: -10.0 };
    assert!(check_busses(&show, &main(0.0)).is_ok());
    assert!(check_busses(&show, &main(0.5)).is_err());
}

#[test]
fn channels_must_fit_the_device() {
    let ag08 = device(Some(8));
    let used = |monitor: &[usize]| {
        vec![(Some("Main".to_string()), vec![1, 2]), (Some("Monitor".to_string()), monitor.to_vec())]
    };
    assert!(check_used(&ag08, None, used(&[7, 8])).is_ok());
    assert_eq!(
        check_used(&ag08, None, used(&[8, 9, 10])),
        Err(AppError::ChannelsMissing {
            bus: Some("Monitor".into()),
            missing: vec![9, 10],
            name: "AG08".into(),
            limit: 8,
            set: false
        }
        .into())
    );
    assert!(check_used(&device(None), None, vec![(None, vec![31, 32])]).is_ok(), "unknown passes");
}

#[test]
fn channels_must_fit_a_set_channel_count() {
    let ag08 = device(Some(8));
    assert_eq!(
        check_used(&ag08, Some(4), vec![(Some("Main".to_string()), vec![4, 5])]),
        Err(AppError::ChannelsMissing {
            bus: Some("Main".into()),
            missing: vec![5],
            name: "AG08".into(),
            limit: 4,
            set: true
        }
        .into())
    );
    assert_eq!(
        check_used(&ag08, Some(10), vec![(Some("Main".to_string()), vec![1, 2])]),
        Err(AppError::DeviceTooFewChannels { name: "AG08".into(), max: 8, channels: 10 }.into())
    );
}

#[test]
fn media_in_use_covers_the_undo_and_redo_history() {
    let sound = |file: &str| Cue::new(CueKind::Sound(SoundCue::new(file)));
    let (kept, deleted) = (sound("bleibt.wav"), sound("geloescht.wav"));
    let id = deleted.id;
    let mut editor = Editor::new(Show { cues: vec![kept, deleted], ..Show::default() });
    editor.mark_saved(editor.show().clone());
    editor.delete(&[id]);
    editor.mark_saved(editor.show().clone());
    // Deleted and saved: only undo can bring it back, so its file stays.
    assert_eq!(media_in(editor.history(), &[]), ["bleibt.wav", "geloescht.wav"]);
    editor.undo();
    editor.change(|s| s.cues.clear());
    editor.undo();
    assert_eq!(
        media_in(editor.history(), &[sound("ablage.wav")]),
        ["ablage.wav", "bleibt.wav", "geloescht.wav"]
    );
}

#[test]
fn a_failed_device_does_not_block_settings_while_cues_run() {
    // Changed audio settings: reopened, refused while cues run.
    assert_eq!(audio_reopen(true, false, true), Ok(true));
    assert!(audio_reopen(true, true, false).is_err());
    // Only failed or lost: tried again while idle, else left alone.
    assert_eq!(audio_reopen(false, true, true), Ok(true));
    assert_eq!(audio_reopen(false, true, false), Ok(false), "e.g. entering show mode mid-show");
    assert_eq!(audio_reopen(false, false, false), Ok(false));
}

#[test]
fn a_reopened_runner_keeps_the_stopwatches() {
    let watch = Stopwatch { id: "w".into(), name: "Pause".into(), countdown: Some(600.0) };
    let show = Show { stopwatches: vec![watch], ..Show::default() };
    let runner = |output: &mut Vec<AudioOutput>| {
        let (out, controller) = AudioOutput::null(48_000, 2, 4);
        output.push(out);
        Runner::new(show.clone(), PathBuf::new(), LocalSettings::default(), controller, Arc::new(FileLoader))
    };
    let mut outputs = Vec::new();
    let mut old = runner(&mut outputs);
    let start = Instant::now();
    old.stopwatch("w", jq_show::StopwatchAction::Start, start);
    let mut new = runner(&mut outputs);
    old.carry_over(&mut new);
    let later = start + Duration::from_secs(90);
    let w = &new.state(later).stopwatches[0];
    assert_eq!((w.running, w.elapsed, w.remaining), (true, 90, Some(510)));
}

#[test]
fn automatic_offsets_join_the_history_and_keep_redo() {
    let mut manual = SoundCue::new("b.wav");
    manual.normalize_db = Some(2.0);
    let (auto, manual) = (Cue::new(CueKind::Sound(SoundCue::new("a.wav"))), Cue::new(CueKind::Sound(manual)));
    let (auto_id, manual_id) = (auto.id, manual.id);
    let mut editor = Editor::new(Show { cues: vec![auto, manual], ..Show::default() });
    editor.change(|s| s.name = "eins".into());
    editor.change(|s| s.name = "zwei".into());
    editor.undo();
    let changes = vec![(auto_id, "a.wav".to_string(), -3.0), (manual_id, "b.wav".to_string(), -5.0)];
    editor.amend(|show| set_offsets(show, &changes, true));
    let offset = |show: &Show, id| match &show.cue(id).unwrap().kind {
        CueKind::Sound(s) => s.normalize_db,
        _ => None,
    };
    assert!(editor.can_redo(), "redo is kept");
    assert!(editor.is_dirty());
    assert_eq!(offset(editor.show(), auto_id), Some(-3.0));
    assert_eq!(offset(editor.show(), manual_id), Some(2.0), "a set offset stays");
    editor.undo();
    assert_eq!(offset(editor.show(), auto_id), Some(-3.0), "undo does not take it back");
    editor.redo();
    editor.redo();
    assert_eq!((editor.show().name.as_str(), offset(editor.show(), auto_id)), ("zwei", Some(-3.0)));
}

#[test]
fn previous_targets_are_found_as_playback_finds_them() {
    let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let previous = || Targets::Previous(PreviousKeyword::Previous);
    let fade = Cue::new(CueKind::control(ControlKind::Volume, previous()));
    let mut position = Cue::new(CueKind::control(ControlKind::Position, previous()));
    if let CueKind::Position(p) = &mut position.kind {
        p.to = PositionTo::NextMark;
    }
    let show = Show { cues: vec![sound.clone(), fade.clone(), position.clone()], ..Show::default() };
    assert_eq!(chosen_targets(&show, &position), [sound.id], "the fade cue in between is passed over");
    assert!(target_problems(&show, &position).is_empty());
    assert_eq!(position_problems(&show, &position, |_| Some(10.0)).len(), 1, "the sound has no marks");

    let wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    let show = Show { cues: vec![wait, fade.clone()], ..Show::default() };
    assert_eq!(target_problems(&show, &fade), [CueProblem::NoPrevious]);
}

fn edit(session: &mut Session, op: EditOp) -> Result<(), Error> {
    session.edit(op, &mut Vec::new())
}

#[test]
fn quick_steps_of_a_field_are_one_undo_step() {
    let dir = tempdir("run");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (first, second) = (add_wait(&mut session), add_wait(&mut session));
    let pre_wait = |session: &Session, id| session.editor.show().cue(id).unwrap().pre_wait;
    let step = |session: &mut Session, id, secs, run| {
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        cue.pre_wait = secs;
        let op = EditOp::UpdateCue { cue: Box::new(cue) };
        session.edit_in_run(op, run, &mut Vec::new()).unwrap();
    };
    step(&mut session, first, 1.0, 1);
    step(&mut session, first, 2.0, 1);
    step(&mut session, first, 3.0, 1);
    step(&mut session, first, 4.0, 2);
    // The same run on another cue is another change.
    step(&mut session, second, 5.0, 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!((pre_wait(&session, first), pre_wait(&session, second)), (4.0, 0.0));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(pre_wait(&session, first), 3.0);
    // After an undo, or with another edit in between, the run starts anew.
    step(&mut session, first, 6.0, 2);
    add_wait(&mut session);
    step(&mut session, first, 7.0, 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(pre_wait(&session, first), 6.0);
    for _ in 0..3 {
        edit(&mut session, EditOp::Undo).unwrap();
    }
    assert_eq!(pre_wait(&session, first), 0.0, "the first run at once");
    assert_eq!(session.editor.show().cues.len(), 2);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dragged_bus_fader_is_one_undo_step() {
    let dir = tempdir("bus-level");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "B")] })
        .unwrap();
    // Saved, and as it is heard.
    let levels = |session: &Session| {
        let state = session.runner.state(Instant::now()).busses;
        let saved = session.editor.show().busses.iter().map(|bus| bus.level_db);
        saved.zip(state).map(|(saved, bus)| (saved, bus.level_db)).collect::<Vec<_>>()
    };
    let live = |session: &mut Session, db: f64| {
        let level = jq_core::Control::BusLevel { bus: "main".into(), db, fade: 0.0, relative: false };
        session.control(level, Instant::now());
    };
    let to = |bus: &str, level_db: f64| EditOp::SetBusLevel { bus: bus.into(), level_db };
    let drag = |session: &mut Session, bus: &str, run: u64, dbs: &[f64]| {
        for &db in dbs {
            session.edit_in_run(to(bus, db), run, &mut Vec::new()).unwrap();
        }
    };
    live(&mut session, -30.0);
    assert_eq!(levels(&session), [(0.0, -30.0), (0.0, 0.0)]);
    // The first move is where it stands: no step, but it is heard there.
    let revision = session.editor.revision();
    drag(&mut session, "main", 1, &[0.0]);
    assert_eq!((session.editor.revision(), levels(&session)[0]), (revision, (0.0, 0.0)));
    drag(&mut session, "main", 1, &[-1.0, -2.0, -2.0, -3.0]);
    drag(&mut session, "b", 1, &[-4.0, -5.0]);
    drag(&mut session, "b", 2, &[-6.0]);
    assert_eq!(levels(&session), [(-3.0, -3.0), (-6.0, -6.0)]);
    live(&mut session, -30.0);
    for want in [[-3.0, -5.0], [-3.0, 0.0], [0.0, 0.0]] {
        edit(&mut session, EditOp::Undo).unwrap();
        let saved: Vec<f64> = levels(&session).iter().map(|(saved, _)| *saved).collect();
        assert_eq!(saved, want);
    }
    assert_eq!(levels(&session)[0], (0.0, 0.0), "the undo of its level replaced the live one");
    assert_eq!(session.editor.show().busses.len(), 2, "the step before is still there");
    edit(&mut session, EditOp::Redo).unwrap();
    assert_eq!(levels(&session)[0], (-3.0, -3.0));

    assert_eq!(edit(&mut session, to("gone", 0.0)), Err(AppError::BusNotFound.into()));
    for db in [6.5, -121.0, f64::NAN, f64::INFINITY] {
        let refused = AppError::BusLevel { bus: "Main".into(), min: SILENCE_DB, max: 6.0 };
        assert_eq!(edit(&mut session, to("main", db)), Err(refused.into()), "{db}");
    }
    // Show mode takes no edit, but live moves.
    session.settings.show_mode = true;
    assert_eq!(edit(&mut session, to("main", -8.0)), Err(AppError::ShowModeLocked.into()));
    let refused = session.edit_in_run(to("main", -8.0), 3, &mut Vec::new());
    assert_eq!(refused, Err(AppError::ShowModeLocked.into()));
    live(&mut session, -9.0);
    assert_eq!(levels(&session)[0], (-3.0, -9.0));
    assert!(!session.editor.show().busses.iter().any(|bus| bus.level_db == -9.0));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// `set` writes a bus's level into the show as one undo step and never only plays; the other lines never write it.
#[test]
fn commands_mix_the_busses() {
    let dir = tempdir("command-bus");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "Foyer")] })
        .unwrap();
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let run = |session: &mut Session, line: &str| {
        let command = command::parse(line).unwrap().unwrap();
        let (changed, done) = session.command(&command, &[], &mut Vec::new());
        done.unwrap().map(|_| changed)
    };
    let foyer = |session: &Session| {
        let state = session.runner.state(Instant::now()).busses.swap_remove(1);
        (session.editor.show().busses[1].level_db, state.level_db, state.muted)
    };
    let show = |session: &Session| session.editor.show().clone();
    for show_mode in [false, true] {
        session.settings.show_mode = show_mode;
        let (before, revision) = (show(&session), session.editor.revision());
        for (line, after) in [
            ("bus 'foyer' live volume -20", (0.0, -20.0, false)),
            ("bus 'foyer' live volume by 5", (0.0, -15.0, false)),
            ("bus 'foyer' mute", (0.0, -15.0, true)),
            ("bus 'foyer' mute toggle", (0.0, -15.0, false)),
            ("bus 'foyer' mute toggle", (0.0, -15.0, true)),
            ("bus 'foyer' mute off", (0.0, -15.0, false)),
            ("bus 'foyer' mute on", (0.0, -15.0, true)),
            ("bus 'foyer' reset", (0.0, 0.0, false)),
        ] {
            assert_eq!(run(&mut session, line), Ok(false), "{line}");
            assert_eq!(foyer(&session), after, "{line}");
        }
        assert_eq!((show(&session), session.editor.revision()), (before, revision), "none is an edit");
    }
    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Err(command::Problem::ShowMode));
    session.settings.show_mode = false;

    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(true));
    assert_eq!(foyer(&session), (-3.0, -3.0, false));
    assert_eq!(run(&mut session, "bus 'Foyer' set volume by -3"), Ok(true));
    assert_eq!(foyer(&session).0, -6.0);
    run(&mut session, "undo").unwrap();
    assert_eq!(foyer(&session).0, -3.0, "each its own step");
    // What it is already: no step, and it plays on as it does.
    run(&mut session, "bus 'Foyer' live volume -30").unwrap();
    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(false));
    assert_eq!(foyer(&session), (-3.0, -30.0, false));
    assert_eq!(run(&mut session, "bus 'Foyer' set volume 90"), Ok(true));
    assert_eq!(foyer(&session).0, session.editor.show().level_limits.of_busses().max_db);

    for line in
        ["cue 1 set bus 'Foyer'", "cue 1 add bus 'Foyer' at -6", "cue 1 set bus 'Main' at -1 + 'Foyer'"]
    {
        let same = show(&session);
        assert_eq!(run(&mut session, line), Ok(true), "{line}");
        assert_ne!(show(&session), same, "{line}");
        run(&mut session, "undo").unwrap();
        assert_eq!(show(&session), same, "{line} is one undo step");
    }
    run(&mut session, "cue 1 add bus 'Foyer' at -6").unwrap();
    assert_eq!(run(&mut session, "cue 1 add bus 'Foyer'"), Ok(false), "it keeps its level there");
    assert_eq!(run(&mut session, "cue 1 remove bus 'Main'"), Ok(true));
    assert_eq!(run(&mut session, "cue 1 remove bus 'Foyer'"), Err(command::Problem::LastBus));

    // The sends a volume cue fades, with all else in the line.
    let kind = ControlKind::Volume;
    edit(&mut session, EditOp::AddControl { kind, index: None, targets: None, group: None }).unwrap();
    let id = session.editor.show().cues[1].id;
    edit(&mut session, EditOp::Renumber).unwrap();
    let same = show(&session);
    let line = "cue 2 set action fade-to and bus 'Foyer' at -10 and volume none";
    assert_eq!(run(&mut session, line), Ok(true));
    let CueKind::Volume(volume) = &session.editor.show().cue(id).unwrap().kind else { panic!() };
    assert_eq!((volume.sends[0].level_db, volume.fades_level()), (-10.0, false));
    assert_eq!(run(&mut session, line), Ok(false), "it is that already");
    let after = show(&session);
    let nothing = "cue 2 set duration 9 and bus none";
    assert_eq!(run(&mut session, nothing), Err(command::Problem::FadesNothing));
    assert_eq!(show(&session), after, "all or nothing");
    run(&mut session, "undo").unwrap();
    assert_eq!(show(&session), same, "one undo step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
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

#[test]
fn new_cues_are_numbered_as_the_show_reads_numbers() {
    let dir = tempdir("numbering");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    edit(&mut session, EditOp::SetNumbering { numbering: Numbering::Parts }).unwrap();
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    assert_eq!(numbers(&session.editor.show().cues), ["1", "1.1", "1.5", "2"], "numbers given stay");
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().numbering, Numbering::Decimal, "an undo step of its own");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_cues_are_numbered_where_they_go() {
    let dir = tempdir("add");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let first = add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: Some(group) }).unwrap();
    edit(&mut session, EditOp::AddGoto { index: None, group: Some(group) }).unwrap();
    edit(&mut session, EditOp::AddScene { index: Some(0) }).unwrap();
    let cues = &session.editor.show().cues;
    assert_eq!(numbers(cues), ["", "1", "1.5", "2", "3"], "scene markers get no number");
    assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"]);
    let wait = session.editor.show().cue(first).unwrap();
    assert_eq!((wait.title.as_str(), wait.follow.when), ("Wait", FollowWhen::End));

    // A control cue on one target is named after it.
    edit(
        &mut session,
        EditOp::AddControl {
            kind: ControlKind::Volume,
            index: None,
            targets: Some(vec![first]),
            group: None,
        },
    )
    .unwrap();
    let fade = session.editor.show().cues.last().unwrap();
    assert_eq!(fade.title, format!("{} Wait", control_title(ControlKind::Volume)));
    assert!(
        matches!(&fade.kind, CueKind::Volume(v) if v.duration == Some(3.0) && v.targets == Targets::Cues(vec![first]))
    );
    let watch = Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None };
    edit(&mut session, EditOp::SetStopwatches { stopwatches: vec![watch] }).unwrap();
    edit(
        &mut session,
        EditOp::AddControl { kind: ControlKind::Stopwatch, index: None, targets: None, group: None },
    )
    .unwrap();
    let stopwatch = session.editor.show().cues.last().unwrap();
    assert!(matches!(&stopwatch.kind, CueKind::Stopwatch(w) if w.stopwatch.as_deref() == Some("w")));
    assert_eq!(stopwatch.title, control_title(ControlKind::Stopwatch), "no single target");

    // Each addition is one undo step; the runner follows.
    let count = session.editor.show().cues.len();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().cues.len(), count - 1);
    assert_eq!(session.runner.show().cues.len(), count - 1);
    assert!(edit(&mut session, EditOp::AddWait { index: None, group: Some(CueId::new()) }).is_err());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn revert_to_saved_undoes_the_edits_since_in_one_step() {
    let dir = tempdir("revert");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    add_wait(&mut session);
    let revision = session.editor.revision();
    assert!(session.editor.is_dirty());
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty() && !session.editor.is_dirty());
    assert!(session.runner.show().cues.is_empty(), "the runner follows");
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.revision(), revision + 1, "nothing to revert: no step");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().cues.len(), 2, "one undo brings both back");

    // In show mode while not locked; the lock stays as it is.
    session.settings.show_mode = true;
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty());
    session.settings.show_mode = false;
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    assert_eq!(edit(&mut session, EditOp::RevertToSaved), Err(AppError::ShowModeLocked.into()));
    session.settings.show_mode = false;
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty() && session.editor.show().show_mode_locked);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nudge_moves_level_pan_and_rate_within_their_limits() {
    let dir = tempdir("nudge");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let sound = |session: &Session| match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Sound(s) => (s.volume_db, s.pan, s.speed.rate),
        _ => unreachable!(),
    };
    let nudge = |session: &mut Session, volume_db, pan, rate| {
        edit(session, EditOp::Nudge { cues: vec![id], volume_db, pan, rate }).unwrap();
    };
    let (db, ..) = sound(&session);
    nudge(&mut session, 1.0, 0.1, 1.0);
    let (after, pan, rate) = sound(&session);
    assert!((after - (db + 1.0)).abs() < 1e-9 && (pan - 0.1).abs() < 1e-9 && (rate - 101.0).abs() < 1e-9);
    nudge(&mut session, 100.0, 5.0, 100.0);
    let limits = session.editor.show().level_limits;
    assert_eq!(sound(&session), (limits.max_db, 1.0, 150.0), "within the limits");
    nudge(&mut session, -200.0, 0.0, 0.0);
    assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "at the minimum it is silence");
    nudge(&mut session, 1.0, 0.0, 0.0);
    assert_eq!(sound(&session).0, limits.min_db + 1.0, "from silence it starts at the minimum");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "each nudge is an undo step");
    assert!(
        edit(&mut session, EditOp::Nudge { cues: vec![CueId::new()], volume_db: 1.0, pan: 0.0, rate: 0.0 })
            .is_err()
    );
    // Quick steps (one run, as the program sends them) are one undo step.
    let before = sound(&session);
    let step = |session: &mut Session, volume_db: f64, pan: f64| {
        let op = EditOp::Nudge { cues: vec![id], volume_db, pan, rate: 0.0 };
        session.edit_in_run(op, 7, &mut Vec::new()).unwrap();
    };
    step(&mut session, 1.0, 0.0);
    step(&mut session, 1.0, 0.0);
    step(&mut session, 0.0, -0.1);
    assert_ne!(sound(&session), before);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(sound(&session), before, "one undo takes back the whole run");
    nudge(&mut session, 0.0, 0.0, 200.0);
    let revision = session.editor.revision();
    nudge(&mut session, 0.0, 0.0, 1.0);
    assert_eq!(session.editor.revision(), revision, "at the limit already: no step");
    session.settings.show_mode = true;
    assert!(
        edit(&mut session, EditOp::Nudge { cues: vec![id], volume_db: 1.0, pan: 0.0, rate: 0.0 }).is_err()
    );
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What the command line does to the show is one undo step each; what it does comes back with the answer.
#[test]
fn commands_edit_and_play() {
    let dir = tempdir("command");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    for _ in 0..2 {
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    }
    let ids: Vec<CueId> = session.editor.show().cues.iter().map(|cue| cue.id).collect();
    let levels = |session: &Session| -> Vec<(f64, f64)> {
        let cues = session.editor.show().cues.iter();
        cues.filter_map(|cue| match &cue.kind {
            CueKind::Sound(s) => Some((s.volume_db, s.speed.transpose)),
            _ => None,
        })
        .collect()
    };
    let run = |session: &mut Session, line: &str| {
        let command = command::parse(line).unwrap().unwrap();
        let (changed, done) = session.command(&command, &ids, &mut Vec::new());
        done.unwrap().map(|done| (changed, done))
    };
    let before = levels(&session);
    let (changed, done) = run(&mut session, "set volume -12 and transpose by -2").unwrap();
    assert!(changed && done.plan.edits && done.plan.cues == ids);
    assert_eq!(levels(&session), [(-12.0, -2.0); 2]);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(levels(&session), before, "all of it is one undo step");
    run(&mut session, "selected set volume 90").unwrap();
    assert_eq!(levels(&session)[0].0, session.editor.show().level_limits.max_db);
    run(&mut session, "set volume -inf").unwrap();
    assert_eq!(levels(&session)[1].0, jq_show::SILENCE_DB);
    assert!(run(&mut session, "armed toggle").unwrap().0);
    assert!(session.editor.show().cues.iter().all(|cue| cue.disarmed));
    let problem = run(&mut session, "selected stop").unwrap_err();
    assert_eq!(problem, command::Problem::NotRunning { cues: ids.clone() });

    let show = |session: &Session| session.editor.show().clone();
    let numbers = |session: &Session| -> Vec<String> {
        session.editor.show().cues.iter().map(|cue| cue.number.clone()).collect()
    };
    let before = show(&session);
    for line in [
        "cue 1 thru 2 set title 'Both'",
        "cue 1 set number 7",
        "cue 2 set notes \"quiet please\"",
        "flag 'again'",
        "flag",
        "set pre-wait by 2 and volume -8 and color #abc",
        "set follow end by 3",
        "set fade-in 1.5",
        "cue 1 set midi 'note 1 60'",
        "cue 1 set loop forever",
        "cue 1 add marks 2 + 3",
        "cue 1 move after cue 2",
        "cue 1 link to cue 2",
        "cue 1 thru 2 group",
        "cue 1 duplicate",
        "cue 1 duplicate linked",
        "cue 1 duplicate linked after cue 2",
        "cue 1 thru 2 duplicate before cue 1",
        "cue 1 delete",
        "cue 1 cut",
        "paste",
        "paste before cue 1",
        "duplicate",
        "cut",
        "cue 2 replace",
    ] {
        let same = show(&session);
        let (changed, _) = run(&mut session, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert!(changed, "{line}");
        assert_ne!(show(&session), same, "{line}");
        assert!(run(&mut session, "undo").unwrap().0);
        assert_eq!(show(&session), same, "{line} is one undo step");
    }
    assert_eq!(show(&session), before);
    for line in
        ["cue 1 set number 1", "cue 1 set bus 'main'", "cue 1 set volume -inf and pan 0", "cue 1 copy"]
    {
        assert!(!run(&mut session, line).unwrap().0, "{line} changes nothing: no undo step");
    }
    assert_eq!(show(&session), before);
    // All or nothing.
    assert!(run(&mut session, "set volume -3 and number 5").is_err());
    assert_eq!(show(&session), before);

    run(&mut session, "cue 1 move after cue 2").unwrap();
    assert_eq!(numbers(&session), ["2", "1"]);
    run(&mut session, "show renumber").unwrap();
    assert_eq!(numbers(&session), ["1", "2"]);
    run(&mut session, "undo 2").unwrap();
    assert_eq!(numbers(&session), ["1", "2"]);
    assert_eq!(show(&session), before);
    run(&mut session, "cue 1 set pre-wait 99:59:59").unwrap();
    run(&mut session, "cue 1 set pre-wait by 99:00:00").unwrap();
    let pre_wait = |session: &Session| session.editor.show().cue(ids[0]).unwrap().pre_wait;
    assert_eq!(pre_wait(&session), command::MAX_SECS, "not beyond the longest time");
    run(&mut session, "undo 2").unwrap();
    assert_eq!(pre_wait(&session), 0.0);
    let (_, done) = run(&mut session, "redo 9").unwrap();
    assert_eq!(done.plan.edit, Some(command::Edit::Redo(2)), "as many as there were");
    run(&mut session, "undo 2").unwrap();

    // What is new is named, to be selected; a group without what is in it.
    for (line, count) in
        [("cue 1 duplicate", 1), ("cue 1 thru 2 duplicate after cue 2", 2), ("cue 1 thru 2 group", 1)]
    {
        let (_, done) = run(&mut session, line).unwrap();
        assert_eq!(done.added.len(), count, "{line}");
        assert!(done.added.iter().all(|id| session.editor.show().index_of(*id).is_some()));
        run(&mut session, "undo").unwrap();
    }

    run(&mut session, "show set locked on").unwrap();
    assert!(session.settings.show_mode && session.editor.show().show_mode_locked);
    assert_eq!(run(&mut session, "show set mode edit"), Err(command::Problem::ModeLocked));
    run(&mut session, "show set locked off and mode edit").unwrap();
    assert!(!session.settings.show_mode && !session.editor.show().show_mode_locked);

    let wait = add_wait(&mut session);
    assert!(run(&mut session, "show set mode show").unwrap().0);
    assert!(session.settings.show_mode);
    assert!(run(&mut session, "cue 1 flag 'loud'").unwrap().0, "also during the show");
    for line in ["undo", "armed", "set volume 0"] {
        assert_eq!(run(&mut session, line), Err(command::Problem::ShowMode), "{line}");
    }
    let command = command::parse("selected start").unwrap().unwrap();
    let (changed, done) = session.command(&command, &[wait], &mut Vec::new());
    assert!(!changed && done.unwrap().is_ok());
    assert!(session.runner.runs(wait));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// `normalized on` takes the offsets from what was measured, in the same undo step as the rest of the line, and says
/// how many files are not measured yet.
#[test]
fn a_command_normalizes() {
    let dir = tempdir("command-normalize");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    let playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["b.wav".into()])));
    let cues = vec![group.clone(), playlist.clone()];
    session.editor.change(|show| show.cues.clone_from(&cues));
    // Any edit: the runner gets the show with it.
    edit(&mut session, EditOp::SetNumbering { numbering: Numbering::default() }).unwrap();
    let loud = Loudness { lufs: Some(-10.0), peak_db: Some(-6.0) };
    session.media.insert("a.wav".into(), MediaFile { loudness: Some(loud), ..MediaFile::new(false) });
    let before = session.editor.show().clone();
    let command = command::parse("set volume -3 and normalized on").unwrap().unwrap();
    let mut notices = Vec::new();
    let (changed, done) = session.command(&command, &[group.id, inner.id, playlist.id], &mut notices);
    done.unwrap().unwrap();
    assert!(changed);
    assert_eq!(notices, [Notice::NormalizeWaiting { count: 1 }]);
    let CueKind::Sound(sound) = &session.editor.show().cue(inner.id).unwrap().kind else { unreachable!() };
    let target = session.editor.show().loudness_target;
    assert_eq!((sound.volume_db, sound.normalize_db), (-3.0, loud.offset(target, NORMALIZE_CEILING)));
    assert!(sound.normalize_db.is_some());
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(*session.editor.show(), before);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nudge_moves_level_and_pan_of_a_live_cue() {
    let mut cue = live("1", LiveCue::new("mic"));
    nudge(&mut cue, LevelLimits::default(), Nudge { volume_db: -2.0, pan: 0.5, rate: 10.0 }, &|_| None);
    assert_eq!(cue.kind, CueKind::Live(LiveCue { volume_db: -2.0, pan: 0.5, ..LiveCue::new("mic") }));
}

#[test]
fn nudge_on_a_playlist_moves_what_is_heard() {
    let mut list = jq_show::PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    list.items[1].overrides.pan = Some(-1.0);
    list.items[1].overrides.rate = Some(80.0);
    let mut cue = Cue::new(CueKind::Playlist(list));
    let limits = LevelLimits::default();
    let by = Nudge { volume_db: 1.0, pan: 0.5, rate: 10.0 };
    let values = |cue: &Cue| match &cue.kind {
        CueKind::Playlist(p) => {
            let own = &p.items[1].overrides;
            (p.volume_db, p.pan, p.speed.rate, own.pan, own.rate)
        }
        _ => unreachable!(),
    };
    let (db, ..) = values(&cue);
    nudge(&mut cue, limits, by, &|_| Some(1));
    assert_eq!(values(&cue), (db + 1.0, 0.0, 100.0, Some(-0.5), Some(90.0)), "the item's own pan and rate");
    nudge(&mut cue, limits, by, &|_| Some(0));
    assert_eq!(
        values(&cue),
        (db + 2.0, 0.5, 110.0, Some(-0.5), Some(90.0)),
        "an item without: the playlist's"
    );
    nudge(&mut cue, limits, by, &|_| None);
    assert_eq!(values(&cue), (db + 3.0, 1.0, 120.0, Some(-0.5), Some(90.0)), "none plays: the playlist's");
}

/// Flags are set in show mode, also in a locked show; the note after the flag is one undo step with it, and a cue
/// that is gone refuses them all.
#[test]
fn flags_are_set_in_show_mode() {
    let dir = tempdir("flags");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_wait(&mut session);
    session.settings.show_mode = true;
    let flag = |note: &str| EditOp::SetFlags { flags: vec![(id, Some(note.into()))] };
    let now = |session: &Session| session.editor.show().cue(id).unwrap().flag.clone();
    session.edit_in_run(flag(""), 1, &mut Vec::new()).unwrap();
    assert_eq!(now(&session).as_deref(), Some(""));
    session.edit_in_run(flag("too loud"), 1, &mut Vec::new()).unwrap();
    assert_eq!(now(&session).as_deref(), Some("too loud"));
    let gone = EditOp::SetFlags { flags: vec![(id, None), (CueId::new(), None)] };
    assert_eq!(edit(&mut session, gone), Err(ShowError::CueNotFound.into()));
    session.settings.show_mode = false;
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(now(&session), None, "flag and note");
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    edit(&mut session, flag("late")).unwrap();
    assert_eq!(now(&session).as_deref(), Some("late"));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_locked_show_takes_no_edits() {
    let dir = tempdir("locked");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    assert!(session.settings.show_mode, "locking enters show mode");
    assert_eq!(
        edit(&mut session, EditOp::AddWait { index: None, group: None }),
        Err(AppError::ShowModeLocked.into())
    );
    assert_eq!(edit(&mut session, EditOp::Undo), Err(AppError::ShowModeLocked.into()));
    assert_eq!(session.editor.show().cues.len(), 1);

    // Unlocking is an edit show mode takes.
    edit(&mut session, EditOp::LockShowMode { locked: false }).unwrap();
    assert!(session.settings.show_mode, "unlocking does not leave show mode");
    session.settings.show_mode = false;
    // An undo that brings the lock back enters show mode again.
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().show_mode_locked && session.settings.show_mode);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pasted_copies_get_new_ids_numbers_and_no_triggers() {
    let dir = tempdir("paste");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let a = add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
    let inner = group_cues(&session, group)[0].id;
    let mut cue = session.editor.show().cue(a).unwrap().clone();
    cue.hotkey = Some(Chord::new("F5", ""));
    cue.midi_trigger = Some(jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 });
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();

    assert!(!session.view().can_paste);
    assert_eq!(
        edit(&mut session, EditOp::Copy { ids: vec![CueId::new()] }),
        Err(ShowError::CueNotFound.into())
    );
    edit(&mut session, EditOp::Copy { ids: vec![a] }).unwrap();
    assert!(session.view().can_paste);
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().cue(a).unwrap().hotkey.is_none(), "copying was no undo step");
    edit(&mut session, EditOp::Redo).unwrap();

    edit(&mut session, EditOp::Paste { after: Some(a), linked: false }).unwrap();
    let copy = &session.editor.show().cues[1];
    assert_ne!(copy.id, a);
    assert_eq!((copy.number.as_str(), copy.hotkey.clone(), copy.midi_trigger), ("1.5", None, None));
    assert_eq!(copy.link, None);
    edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
    assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"], "a number of the group");

    edit(&mut session, EditOp::Paste { after: None, linked: true }).unwrap();
    let linked = session.editor.show().cues.last().unwrap();
    assert!(linked.link.is_some());
    assert_eq!(linked.link, session.editor.show().cue(a).unwrap().link, "the original is linked too");

    // Groups go into groups, three deep at most.
    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
    let in_copy = group_cues(&session, group)
        .iter()
        .find_map(|cue| match &cue.kind {
            CueKind::Group(copy) => copy.cues.first().map(|cue| cue.id),
            _ => None,
        })
        .expect("the copy in the group");
    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    assert_eq!(
        edit(&mut session, EditOp::Paste { after: Some(in_copy), linked: false }),
        Err(AppError::NoGroupInGroup.into()),
        "two levels into the second"
    );
    // Scene markers stay out of groups.
    edit(&mut session, EditOp::AddScene { index: None }).unwrap();
    let scene = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::Copy { ids: vec![scene] }).unwrap();
    assert_eq!(
        edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }),
        Err(AppError::SceneMainOnly.into())
    );
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_pasted_groups_cues_are_numbered_after_it() {
    let dir = tempdir("paste-group");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues[1].id;
    for _ in 0..3 {
        edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
    }
    let mut bare = group_cues(&session, group)[1].clone();
    bare.number.clear();
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(bare) }).unwrap();
    let numbers = |session: &Session, index: usize| {
        let cue = &session.editor.show().cues[index];
        (cue.number.clone(), group_cues(session, cue.id).iter().map(|c| c.number.clone()).collect::<Vec<_>>())
    };
    let expected = |group: &str, inside: [&str; 3]| (group.to_owned(), inside.map(str::to_owned).to_vec());
    assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));

    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));
    assert_eq!(numbers(&session, 2), expected("3", ["3.1", "", "3.2"]));
    assert_eq!(numbers(&session, 3), expected("4", ["4.1", "", "4.2"]));

    // Moved by cutting: nothing has its numbers, so it keeps them.
    edit(&mut session, EditOp::Cut { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(numbers(&session, 3), expected("2", ["2.1", "", "2.3"]));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cut_and_paste_replace_swap_cues_in_one_step() {
    let dir = tempdir("replace");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (a, b, c) = (add_wait(&mut session), add_wait(&mut session), add_wait(&mut session));
    let title = |session: &mut Session, id: CueId, title: &str| {
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        cue.title = title.into();
        edit(session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    };
    title(&mut session, a, "A");
    title(&mut session, c, "C");
    let titles = |session: &Session| -> Vec<String> {
        session.editor.show().cues.iter().map(|c| c.title.clone()).collect()
    };

    edit(&mut session, EditOp::Cut { ids: vec![c] }).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"]);
    edit(&mut session, EditOp::PasteReplace { ids: vec![a], swap: true }).unwrap();
    assert_eq!(titles(&session), ["C", "Wait"]);
    assert_eq!(session.editor.show().cues[1].id, b);
    // The replaced cue is on the clipboard now.
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(titles(&session), ["C", "Wait", "A"]);

    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"], "deleting and pasting were one step");
    edit(&mut session, EditOp::PasteReplace { ids: vec![], swap: false }).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"], "nothing to replace");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn show_settings_are_checked_before_they_change() {
    let dir = tempdir("show-settings");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let watch = |id: &str, name: &str, countdown| Stopwatch { id: id.into(), name: name.into(), countdown };
    for bad in [
        vec![watch("w", "Pause", Some(0.0))],
        vec![watch("w", "Pause", Some(MAX_COUNTDOWN + 1.0))],
        vec![watch("w", "Pause", None), watch("w", "Akt", None)],
        vec![watch(" ", "Pause", None)],
        vec![watch("w", " ", None)],
    ] {
        assert!(edit(&mut session, EditOp::SetStopwatches { stopwatches: bad.clone() }).is_err(), "{bad:?}");
    }
    assert!(session.editor.show().stopwatches.is_empty());
    let fine = vec![watch("w", "Pause", Some(900.0)), watch("v", "Akt", None)];
    edit(&mut session, EditOp::SetStopwatches { stopwatches: fine.clone() }).unwrap();
    assert_eq!(session.editor.show().stopwatches, fine);

    let device = |id: &str, host: &str, port| NetDevice {
        id: id.into(),
        name: "Licht".into(),
        host: host.into(),
        port,
        template: None,
    };
    for bad in [
        vec![device("l", "", 8000)],
        vec![device("l", "10.0.0.2", 0)],
        vec![device("l", "10.0.0.2", 8000), device("l", "10.0.0.3", 8000)],
    ] {
        assert!(edit(&mut session, EditOp::SetDevices { devices: bad.clone() }).is_err(), "{bad:?}");
    }
    edit(&mut session, EditOp::SetDevices { devices: vec![device("l", "10.0.0.2", 8000)] }).unwrap();
    edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
    let osc = session.editor.show().cues.last().unwrap();
    assert!(matches!(&osc.kind, CueKind::Osc(o) if o.device.as_deref() == Some("l")), "the first device");

    assert!(edit(&mut session, EditOp::SetNormalization { target: -50.0, on_import: true }).is_err());
    edit(&mut session, EditOp::SetNormalization { target: -23.0, on_import: true }).unwrap();
    let show = session.editor.show();
    assert_eq!((show.loudness_target, show.normalize_on_import), (-23.0, true));

    let fade = Exclusive { on: true, fade: -1.0, ..Exclusive::default() };
    assert!(edit(&mut session, EditOp::SetExclusive { exclusive: fade }).is_err(), "no negative fade");
    let mut cue = session.editor.show().cues.last().unwrap().clone();
    cue.others = Some(jq_show::OthersEffect { duck_db: 5.0, ..Default::default() });
    let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
    assert!(edit(&mut session, changed).is_err(), "ducking lowers");
    for (threshold_db, fits) in [(3.0, false), (f64::NAN, false), (-30.0, true)] {
        let key = Some(jq_show::DuckKey { threshold_db, ..Default::default() });
        cue.others = Some(jq_show::OthersEffect { key, ..Default::default() });
        let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
        assert_eq!(edit(&mut session, changed).is_ok(), fits, "{threshold_db}");
    }
    let on = Exclusive { on: true, ..Exclusive::default() };
    edit(&mut session, EditOp::SetExclusive { exclusive: on.clone() }).unwrap();
    assert_eq!(session.editor.show().exclusive, on);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cue_edits_are_checked_and_capped() {
    let dir = tempdir("update");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let mut sound = session.editor.show().cues[0].clone();
    let wait = add_wait(&mut session);

    if let CueKind::Sound(s) = &mut sound.kind {
        s.volume_db = 20.0;
    }
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).unwrap();
    let volume = |session: &Session| match &session.editor.show().cues[0].kind {
        CueKind::Sound(s) => s.volume_db,
        _ => panic!(),
    };
    assert_eq!(volume(&session), LevelLimits::default().max_db, "capped at the show's maximum");
    let unknown = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    assert_eq!(
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(unknown.clone()) }),
        Err(ShowError::CueNotFound.into())
    );
    assert_eq!(
        edit(&mut session, EditOp::UpdateCues { cues: vec![sound.clone(), unknown] }),
        Err(ShowError::CueNotFound.into())
    );
    sound.hotkey = Some(Chord::new("Space", " "));
    assert!(edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).is_err(), "GO's key");

    // New limits bring the volumes in at once.
    assert!(
        edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: 0.0, min_db: -3.0 } })
            .is_err()
    );
    edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: -6.0, min_db: -60.0 } })
        .unwrap();
    assert_eq!(volume(&session), -6.0);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(volume(&session), 6.0, "with the limits, in one step");

    assert_eq!(
        edit(&mut session, EditOp::SetCueType { ids: vec![wait], kind: ControlKind::Pan }),
        Err(AppError::ConvertControlOnly.into())
    );
    edit(
        &mut session,
        EditOp::AddControl { kind: ControlKind::Volume, index: None, targets: None, group: None },
    )
    .unwrap();
    let fade = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::SetCueType { ids: vec![fade], kind: ControlKind::Pan }).unwrap();
    assert!(matches!(session.editor.show().cue(fade).unwrap().kind, CueKind::Pan(_)));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn picked_files_are_stored_relative_linked_or_copied() {
    let dir = tempdir("import");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.file.media_dir();
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for path in [
        media.join("inside.wav"),
        media.join("clash.wav"),
        outside.join("clash.wav"),
        outside.join("far.wav"),
    ] {
        std::fs::write(&path, path.to_string_lossy().as_bytes()).unwrap();
    }
    let add = |session: &mut Session, path: PathBuf, import: Import| {
        let mut notices = Vec::new();
        session
            .edit(EditOp::AddSounds { paths: vec![path], index: None, import, group: None }, &mut notices)
            .unwrap();
        notices
    };
    let last_file = |session: &Session| match &session.editor.show().cues.last().unwrap().kind {
        CueKind::Sound(s) => s.file.clone(),
        _ => panic!(),
    };
    let copy = |choice: Option<OnClash>| Import {
        copy_outside: true,
        on_clash: choice.map(|c| (outside.join("clash.wav"), c)).into_iter().collect(),
    };

    assert!(add(&mut session, media.join("inside.wav"), Import::default()).is_empty());
    assert_eq!(last_file(&session), "inside.wav");
    assert_eq!(session.editor.show().cues[0].title, "inside");

    let notices = add(&mut session, outside.join("far.wav"), Import::default());
    assert!(
        matches!(&notices[..], [Notice::OutsideShowFolder { path }] if path.contains("far.wav")),
        "{notices:?}"
    );
    let linked = last_file(&session);
    assert!(Path::new(&linked).is_absolute() && !linked.contains('\\'), "{linked}");

    let count = session.editor.show().cues.len();
    assert!(add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::Skip))).is_empty());
    assert_eq!(session.editor.show().cues.len(), count, "skipped");
    add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::UseExisting)));
    assert_eq!(last_file(&session), "clash.wav");
    assert!(session.copies.is_empty(), "the file there is used");

    let notices = add(&mut session, outside.join("clash.wav"), copy(None));
    let renamed = last_file(&session);
    assert_ne!(renamed, "clash.wav");
    assert!(matches!(&notices[..], [Notice::NameTaken { stored, .. }] if stored == &renamed), "{notices:?}");
    assert!(session.view().cue_info.values().any(|i| i.importing), "plays once copied");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !session.copies.is_empty() && Instant::now() < deadline {
        session.media_tick(&mut Vec::new());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read(media.join(&renamed)).unwrap(),
        std::fs::read(outside.join("clash.wav")).unwrap()
    );
    let gone = EditOp::AddSounds {
        paths: vec![outside.join("gone.wav")],
        index: None,
        import: Import::default(),
        group: None,
    };
    let error = edit(&mut session, gone).unwrap_err();
    assert!(error.to_string().contains("gone.wav"), "{error}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

const X32: &str = "ddad2594-fb4e-4094-9c37-e7f283ecf29f";

fn add_preset(
    session: &mut Session,
    preset: &str,
    params: &[(&str, f64)],
    notices: &mut Vec<Notice>,
) -> CueId {
    let params = params.iter().map(|(key, value)| (key.to_string(), ParamValue::Number(*value))).collect();
    let op = EditOp::AddPreset {
        library: X32.parse().unwrap(),
        preset: preset.into(),
        params,
        index: None,
        group: None,
    };
    session.edit(op, notices).unwrap();
    session.editor.show().cues.last().unwrap().id
}

fn osc_of(session: &Session, id: CueId) -> OscCue {
    match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Osc(osc) => osc.clone(),
        other => panic!("{other:?}"),
    }
}

fn preset_state(session: &Session, id: CueId) -> PresetState {
    session.cue_info(session.editor.show().cue(id).unwrap()).unwrap().preset.unwrap()
}

#[test]
fn presets_add_cues_and_their_device_in_one_step() {
    let dir = tempdir("preset-add");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let mut notices = Vec::new();
    let mute = add_preset(&mut session, "ch-mute", &[("ch", 5.0)], &mut notices);
    let cue = session.editor.show().cue(mute).unwrap();
    assert_eq!((cue.number.as_str(), cue.title.as_str()), ("1", "Ch 5: Mute"));
    assert_eq!(osc_of(&session, mute).messages[0].address, "/ch/05/mix/on");
    let devices = &session.editor.show().devices;
    assert_eq!(devices.len(), 1);
    assert_eq!((devices[0].id.as_str(), devices[0].host.as_str(), devices[0].port), ("x32", "", 10023));
    assert_eq!(osc_of(&session, mute).device.as_deref(), Some("x32"));
    assert!(matches!(&notices[..], [Notice::LibraryDeviceAdded { port: 10023, .. }]));
    // The next one goes to the same device.
    notices.clear();
    let scene = add_preset(&mut session, "scene", &[("scene", 3.0)], &mut notices);
    assert_eq!(osc_of(&session, scene).device.as_deref(), Some("x32"));
    assert_eq!(session.editor.show().devices.len(), 1);
    assert!(notices.is_empty());
    assert!(
        matches!(preset_state(&session, scene), PresetState::Linked { ref modified, update: None, .. } if modified.is_empty())
    );
    // Undo takes the cue and the device it brought.
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().cues.is_empty() && session.editor.show().devices.is_empty());
    // Out-of-range parameters change nothing.
    let op = EditOp::AddPreset {
        library: X32.parse().unwrap(),
        preset: "ch-mute".into(),
        params: BTreeMap::from([("ch".to_string(), ParamValue::Number(33.0))]),
        index: None,
        group: None,
    };
    assert!(matches!(edit(&mut session, op), Err(Error::App(AppError::Preset { .. }))));
    assert!(session.editor.show().cues.is_empty());
}

#[test]
fn preset_cues_reset_per_field_or_whole_and_take_new_parameters() {
    let dir = tempdir("preset-reset");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_preset(&mut session, "ch-fader", &[("ch", 2.0), ("level", -10.0)], &mut Vec::new());
    let mut cue = session.editor.show().cue(id).unwrap().clone();
    cue.notes = "check".into();
    cue.pre_wait = 2.0;
    if let CueKind::Osc(osc) = &mut cue.kind {
        osc.messages[0].address = "/ch/03/mix/fader".into();
    }
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    let PresetState::Linked { modified, .. } = preset_state(&session, id) else { panic!() };
    assert_eq!(modified, vec!["messages", "notes", "pre_wait"]);
    edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: Some(vec!["messages".into()]) })
        .unwrap();
    assert_eq!(osc_of(&session, id).messages[0].address, "/ch/02/mix/fader");
    assert_eq!(session.editor.show().cue(id).unwrap().notes, "check");
    edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    assert_eq!((cue.notes.as_str(), cue.pre_wait, cue.number.as_str()), ("", 0.0, "1"));
    // Other parameters: the address and title follow, the rest stays.
    let mut with_notes = cue.clone();
    with_notes.notes = "kept".into();
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(with_notes) }).unwrap();
    let params = BTreeMap::from([
        ("ch".to_string(), ParamValue::Number(7.0)),
        ("level".into(), ParamValue::Number(0.0)),
    ]);
    edit(&mut session, EditOp::SetPresetParams { id, params }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    assert_eq!((cue.title.as_str(), cue.notes.as_str()), ("Ch 7 fader to 0 dB", "kept"));
    assert_eq!(osc_of(&session, id).messages[0].args, vec![jq_show::OscArg::Float(0.75)]);
    assert_eq!(cue.preset.as_ref().unwrap().params["ch"], ParamValue::Number(7.0));
    // Detached, it is a plain cue.
    edit(&mut session, EditOp::DetachPreset { ids: vec![id] }).unwrap();
    assert!(session.editor.show().cue(id).unwrap().preset.is_none());
    assert!(matches!(
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }),
        Err(Error::App(AppError::NotFromPreset))
    ));
}

#[test]
fn a_show_works_without_the_library_its_cues_came_from() {
    let dir = tempdir("preset-missing");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_preset(&mut session, "dca-mute", &[("n", 4.0)], &mut Vec::new());
    let made = session.editor.show().clone();
    save(&mut session, &writer).unwrap();
    drop(session);
    // Another machine: no libraries at all.
    let mut elsewhere = open_session_with(&dir, &writer, Libraries::none(), &mut Vec::new());
    let show = elsewhere.editor.show();
    assert_eq!(show.cues, made.cues, "the cue is all in the show file");
    assert_eq!(show.devices, made.devices);
    assert_eq!(osc_of(&elsewhere, id).messages[0].address, "/dca/4/on");
    assert!(matches!(preset_state(&elsewhere, id), PresetState::Missing));
    // It edits like any cue; only resetting needs the library.
    let mut cue = elsewhere.editor.show().cue(id).unwrap().clone();
    cue.title = "Band off".into();
    edit(&mut elsewhere, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    assert!(matches!(
        edit(&mut elsewhere, EditOp::ResetToPreset { ids: vec![id], fields: None }),
        Err(Error::App(AppError::LibraryNotFound))
    ));
    assert_eq!(elsewhere.editor.show().cue(id).unwrap().preset, made.cues[0].preset);
}

#[test]
fn a_cue_saved_as_a_preset_links_to_it_and_its_cues_reuse_the_device() {
    let dir = tempdir("preset-save");
    let libraries_dir = dir.join("libraries");
    let (writer, _) = Writer::spawn();
    let mut session =
        open_session_with(&dir, &writer, Libraries::load(Some(libraries_dir), None, None), &mut Vec::new());
    edit(
        &mut session,
        EditOp::SetDevices {
            devices: vec![NetDevice {
                id: "lx".into(),
                name: "Desk".into(),
                host: "10.0.0.9".into(),
                port: 9000,
                template: None,
            }],
        },
    )
    .unwrap();
    edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let library = session
        .libraries
        .create(jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new())
        .unwrap();
    let draft: jq_library::PresetDraft = serde_json::from_value(serde_json::json!({
        "title": { "en": "Go {pb}" },
        "params": [{
            "id": "pb", "label": { "en": "Playback" }, "type": "int", "min": 1, "max": 10, "default": 1,
            "targets": [{ "pointer": "/messages/0/address", "segment": 2 }]
        }]
    }))
    .unwrap();
    // The default cue sends "/pb/1/go".
    edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    let reference = cue.preset.clone().unwrap();
    assert_eq!(
        (reference.preset.as_str(), reference.params["pb"].clone()),
        ("go-pb", ParamValue::Number(1.0))
    );
    assert_eq!(
        session.editor.show().devices[0].template,
        Some(DeviceTemplateRef { library, device: "desk".into() })
    );
    // A cue from the new preset goes to the same device, adding none.
    let mut notices = Vec::new();
    let op = EditOp::AddPreset {
        library,
        preset: "go-pb".into(),
        params: BTreeMap::from([("pb".to_string(), ParamValue::Number(4.0))]),
        index: None,
        group: None,
    };
    session.edit(op, &mut notices).unwrap();
    assert!(notices.is_empty());
    let added = session.editor.show().cues.last().unwrap().id;
    assert_eq!(osc_of(&session, added).device.as_deref(), Some("lx"));
    assert_eq!(osc_of(&session, added).messages[0].address, "/pb/4/go");
    assert_eq!(session.editor.show().devices.len(), 1);
    // Bundled libraries are not changed in place.
    let x32: uuid::Uuid = X32.parse().unwrap();
    let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "X" } })).unwrap();
    assert!(matches!(
        edit(&mut session, EditOp::SavePreset { id, library: x32, draft, link: false }),
        Err(Error::App(AppError::LibraryNotOwn))
    ));
}

fn board(session: &mut Session, op: BoardOp) -> Result<(), Error> {
    edit(session, EditOp::Board(op))
}

/// Carries out an op that adds cues with them on buttons.
fn fill(session: &mut Session, cell: Cell, op: EditOp) -> Result<(), Error> {
    let page = session.show().soundboard.first().map(|page| page.id);
    board(session, BoardOp::Fill { page, cell, op: Box::new(op) })
}

/// The cells of the first page's buttons and the titles of their cues, row by row.
fn board_titles(session: &Session) -> Vec<(u8, u8, String)> {
    let show = session.show();
    let mut titles: Vec<_> = show.soundboard[0]
        .buttons
        .iter()
        .map(|b| (b.cell.row, b.cell.column, show.cue(b.cue_id().unwrap()).unwrap().title.clone()))
        .collect();
    titles.sort();
    titles
}

#[test]
fn files_dropped_on_the_board_fill_cells_and_are_known_everywhere() {
    let dir = tempdir("board-files");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.media_dir();
    std::fs::create_dir_all(&media).unwrap();
    let paths: Vec<PathBuf> = ["a.wav", "b.wav", "c.wav"].iter().map(|name| media.join(name)).collect();
    paths.iter().for_each(|path| std::fs::write(path, b"x").unwrap());
    let sounds = |paths: &[PathBuf]| EditOp::AddSounds {
        paths: paths.to_vec(),
        index: None,
        import: Import::default(),
        group: None,
    };
    fill(&mut session, Cell::new(4, 0), sounds(&paths[..2])).unwrap();
    let show = session.show();
    assert_eq!((show.soundboard.len(), show.cues.len()), (1, 0), "a first page, nothing in the list");
    assert_eq!(board_titles(&session), [(0, 4, "a".into()), (1, 0, "b".into())]);
    let cue = session.show().board_cues().next().unwrap().clone();
    assert_eq!((cue.number.as_str(), cue.second_trigger), ("", SecondTrigger::Restart));
    let used = session.used_media().unwrap().files;
    assert_eq!(used, ["a.wav", "b.wav"], "the clean-up leaves them");
    assert!(session.media.contains_key("a.wav"), "their lengths are read");

    // Relinked like a cue of the list.
    let op =
        EditOp::RelinkFile { old_path: "a.wav".into(), path: paths[2].clone(), import: Import::default() };
    edit(&mut session, op).unwrap();
    assert_eq!(session.show().cue(cue.id).unwrap().media_files(), ["c.wav"]);

    save(&mut session, &writer).unwrap();
    let before = session.show().clone();
    drop(session);
    let mut session = open_session(&dir, &writer);
    assert_eq!(session.show(), &before, "saved and read again");
    edit(&mut session, EditOp::Delete { ids: vec![cue.id] }).unwrap();
    assert_eq!(session.show().buttons().count(), 1);
    assert!(session.used_media().unwrap().files.contains(&"c.wav".to_owned()), "undo brings it back");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.show(), &before);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cues_move_between_the_list_and_the_board_by_the_clipboard() {
    let dir = tempdir("board-clipboard");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
    edit(&mut session, placeholder()).unwrap();
    let listed = session.show().cues[0].id;
    edit(&mut session, EditOp::Copy { ids: vec![listed] }).unwrap();
    let paste = || EditOp::Paste { after: None, linked: false };
    fill(&mut session, Cell::new(1, 1), paste()).unwrap();
    let own = session.show().board_cues().next().unwrap().id;
    assert_ne!(own, listed);

    // A copy of the button and what is pasted "after" it go beside it, never into the list.
    edit(&mut session, EditOp::Duplicate { id: own, linked: false }).unwrap();
    edit(&mut session, EditOp::Paste { after: Some(own), linked: false }).unwrap();
    let cells: Vec<Cell> = session.show().buttons().map(|button| button.cell).collect();
    assert_eq!(cells, [Cell::new(1, 1), Cell::new(2, 1), Cell::new(3, 1)]);
    assert_eq!(session.show().cues.len(), 1);

    // In place of a button, as one step.
    edit(&mut session, EditOp::PasteReplace { ids: vec![own], swap: false }).unwrap();
    assert!(session.show().cue(own).is_none());
    assert!(session.show().soundboard[0].at(Cell::new(1, 1)).is_some());
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.show().cue(own).is_some());

    // Back into the list it gets a number again.
    edit(&mut session, EditOp::Cut { ids: vec![own] }).unwrap();
    edit(&mut session, paste()).unwrap();
    assert_eq!(numbers(&session.show().cues), ["1", "2"]);
    assert_eq!(session.show().buttons().count(), 2);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn buttons_swap_and_pages_keep_room_for_them() {
    let dir = tempdir("board-cells");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let goto = || EditOp::AddGoto { index: None, group: None };
    fill(&mut session, Cell::new(0, 0), goto()).unwrap();
    fill(&mut session, Cell::new(4, 3), goto()).unwrap();
    board(&mut session, BoardOp::AddPage).unwrap();
    let (first, second) = (session.show().soundboard[0].id, session.show().soundboard[1].id);
    let ids: Vec<ButtonId> = session.show().buttons().map(|button| button.id).collect();
    let place = |session: &Session, id: ButtonId| {
        let page = session.show().soundboard.iter().position(|p| p.buttons.iter().any(|b| b.id == id));
        (page.unwrap(), session.show().button(id).unwrap().cell)
    };
    let step = |button, page, cell| BoardOp::MoveButton { button, page, cell };
    board(&mut session, step(ids[0], first, Cell::new(4, 3))).unwrap();
    assert_eq!(place(&session, ids[0]), (0, Cell::new(4, 3)));
    assert_eq!(place(&session, ids[1]), (0, Cell::new(0, 0)));
    board(&mut session, step(ids[0], second, Cell::new(2, 2))).unwrap();
    assert_eq!(place(&session, ids[0]), (1, Cell::new(2, 2)));
    assert!(board(&mut session, step(ids[0], second, Cell::new(5, 0))).is_err(), "outside the grid");

    let small = BoardPage { columns: 1, rows: 1, ..session.show().soundboard[1].clone() };
    board(&mut session, BoardOp::SetPage { page: BoardPage { buttons: vec![], ..small } }).unwrap();
    let page = &session.show().soundboard[1];
    assert_eq!((page.columns, page.rows, page.buttons.len()), (3, 3, 1));

    board(&mut session, BoardOp::DuplicatePage { page: second }).unwrap();
    board(&mut session, BoardOp::MovePage { page: second, to: 0 }).unwrap();
    assert_eq!(session.show().soundboard[0].id, second);
    board(&mut session, BoardOp::DeletePage { page: second }).unwrap();
    assert_eq!(session.show().soundboard.len(), 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.show().soundboard[0].buttons.len(), 1, "page and buttons in one step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_full_page_grows_and_then_refuses() {
    let dir = tempdir("board-full");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
    for _ in 0..21 {
        fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
    }
    assert_eq!(session.show().soundboard[0].rows, 5);
    for _ in 21..50 {
        fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
    }
    let refused = fill(&mut session, Cell::new(0, 0), placeholder());
    assert!(matches!(refused, Err(Error::App(AppError::BoardFull { free: 0, wanted: 1 }))));
    let wait = EditOp::AddWait { index: None, group: None };
    assert!(matches!(fill(&mut session, Cell::new(0, 0), wait), Err(Error::App(AppError::NotOnBoard))));
    // A refused one leaves nothing behind that would send the next cue to the board.
    edit(&mut session, placeholder()).unwrap();
    assert_eq!(session.show().cues.len(), 1);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_button_starting_a_listed_cue_has_triggers_of_its_own() {
    let dir = tempdir("board-link");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let listed = session.show().cues[0].id;
    let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![listed] };
    board(&mut session, links).unwrap();
    let button = session.show().buttons().next().unwrap().id;
    let key = Chord::new("KeyB", "b");
    let with = |hotkey: &Chord| BoardOp::SetLink {
        button,
        link: ButtonLink { hotkey: Some(hotkey.clone()), ..ButtonLink::new(listed) },
    };
    assert!(board(&mut session, with(&Chord::new("Space", " "))).is_err(), "GO's key");
    board(&mut session, with(&key)).unwrap();
    assert_eq!(session.show().buttons().next().unwrap().hotkey(), Some(&key));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listed_cues_are_copied_onto_buttons_with_their_references() {
    let dir = tempdir("board-copies");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    for _ in 0..2 {
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    }
    edit(&mut session, EditOp::AddGoto { index: None, group: None }).unwrap();
    let ids: Vec<CueId> = session.show().cues.iter().map(|cue| cue.id).collect();
    let (first, stop, goto) = (ids[0], ids[1], ids[2]);
    session.editor.change(|show| {
        show.cues[0].hotkey = Some(Chord::new("KeyB", "b"));
        show.cues[1].kind = CueKind::StartStop(jq_show::StartStopCue::new(
            Targets::Cues(vec![first]),
            jq_show::StartStopAction::Stop,
        ));
        if let CueKind::GoTo(go) = &mut show.cues[2].kind {
            go.target = Some(first);
        }
    });
    let copies = BoardOp::AddCopies { page: None, cell: Cell::new(0, 0), cues: vec![goto, stop, first] };
    board(&mut session, copies).unwrap();
    let show = session.show();
    assert_eq!(show.cues.len(), 3, "the list keeps its cues");
    let own: Vec<&Cue> = show.board_cues().collect();
    assert_eq!(own.len(), 3);
    assert!(own.iter().all(|cue| cue.number.is_empty() && cue.hotkey.is_none()), "no number, no key");
    assert!(own.iter().all(|cue| !ids.contains(&cue.id)));
    let CueKind::StartStop(control) = &own[1].kind else { panic!("in list order: {:?}", own[1].kind) };
    assert_eq!(control.targets, Targets::Cues(vec![own[0].id]), "it acts on the copy");
    let CueKind::GoTo(go) = &own[2].kind else { panic!("{:?}", own[2].kind) };
    assert_eq!(go.target, Some(first), "only the list's cues can be gone to");
    assert_eq!(show.cues[0].hotkey, Some(Chord::new("KeyB", "b")), "the original keeps its key");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_button_can_do_an_action_instead_of_starting_a_cue() {
    let dir = tempdir("board-action");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let add = |page, action| BoardOp::AddAction { page, cell: Cell::new(1, 0), action };
    board(&mut session, add(None, jq_show::BoardAction::FadeAll)).unwrap();
    let page = session.show().soundboard[0].id;
    board(&mut session, add(Some(page), jq_show::BoardAction::OpenPage(page))).unwrap();
    let buttons: Vec<_> = session.show().buttons().map(|b| (b.id, b.cell, b.content.clone())).collect();
    assert_eq!(buttons[1].1, Cell::new(2, 0), "the next free cell");

    let (button, ButtonContent::Action(action)) = (buttons[0].0, &buttons[0].2) else { unreachable!() };
    let with = |hotkey, label: &str| BoardOp::SetAction {
        button,
        action: ButtonAction { hotkey: Some(hotkey), label: Some(label.into()), ..action.clone() },
    };
    assert!(board(&mut session, with(Chord::new("Space", " "), "")).is_err(), "GO's key");
    board(&mut session, with(Chord::new("KeyB", "b"), " ")).unwrap();
    session.learning = Some(LearnTarget::Button { button });
    session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut Vec::new());
    let ButtonContent::Action(action) = &session.show().button(button).unwrap().content else {
        unreachable!()
    };
    assert_eq!((action.label.as_deref(), action.action), (None, jq_show::BoardAction::FadeAll));
    assert!(action.hotkey.is_some() && action.midi_trigger.is_some());
    let link = ButtonLink::new(CueId::new());
    assert!(board(&mut session, BoardOp::SetLink { button, link }).is_err(), "it stays an action");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
