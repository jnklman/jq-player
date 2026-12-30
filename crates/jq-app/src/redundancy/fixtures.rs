//! A show and the states of the two computers, for the tests of what is said about them.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use jq_backend::redundancy::{
    FolderQuestion, LastCommand, LastGo, LinkState, MediaCopy, NotReady, PeerState, Phase, RedundancyState,
    Together, Trial, Unsent,
};
use jq_core::{ActiveState, Commanded, CueName, OutgoingMessage, RedundancyRole};
use jq_show::{Cue, CueKind, MidiCue, MidiMessage, OscCue, OscMessage, SoundCue};

use crate::model::{RunState, ShowModel, View};
use crate::store::Store;

/// Half past eight in the evening, or so: the same moment in every test.
pub fn evening() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_400_467)
}

/// A show in show mode with cues of sound and messages: 12 to 17.
pub fn show() -> View {
    let mut view = View { name: "Winter’s Tale".into(), ..View::default() };
    view.show.name.clone_from(&view.name);
    view.settings.show_mode = true;
    view.media_dir_exists = true;
    view.media_dir = "/shows/winters-tale/media".into();
    view.audio.device = "Dante 8".into();
    (view.audio.sample_rate, view.audio.channels, view.audio.max_channels) = (48_000, 8, Some(8));
    let osc = OscMessage { address: "/pb/1/go".into(), args: Vec::new() };
    let strobe = MidiCue { messages: vec![MidiMessage::ProgramChange { channel: 0, program: 4 }] };
    let sound = || CueKind::Sound(SoundCue::new("a.wav"));
    let cues = [
        ("12", "Court music", sound()),
        ("13", "Light desk", CueKind::Osc(OscCue { device: None, messages: vec![osc] })),
        ("14", "Storm, loop", sound()),
        ("15", "Strobe", CueKind::Midi(strobe)),
        ("16", "Bear enters", sound()),
        ("17", "Thunder", sound()),
    ];
    view.show.cues = cues
        .into_iter()
        .map(|(number, title, kind)| {
            let mut cue = Cue::new(kind);
            (cue.number, cue.title) = (number.into(), title.into());
            cue
        })
        .collect();
    view
}

pub fn of_role(role: RedundancyRole, phase: Phase) -> RedundancyState {
    let ((own, own_address), (other, other_address)) = match role {
        RedundancyRole::Backup => (("FOH-2", "192.168.10.3"), ("FOH-1", "192.168.10.2")),
        RedundancyRole::Primary | RedundancyRole::Standalone => {
            (("FOH-1", "192.168.10.2"), ("FOH-2", "192.168.10.3"))
        }
    };
    let mut state = RedundancyState { role, phase, name: own.into(), port: 53_210, ..Default::default() };
    state.settings.role = role;
    state.settings.address = (role == RedundancyRole::Backup).then(|| "192.168.10.2".into());
    if role != RedundancyRole::Standalone {
        state.paired = true;
        state.link = LinkState::Connected;
        state.peer = Some(PeerState {
            name: other.into(),
            address: Some(other_address.into()),
            latency_ms: Some(0),
            leads: !phase.leads(),
            lacks: phase.leads().then(Vec::new),
            health: None,
        });
        state.addresses = vec![own_address.into()];
    }
    state
}

/// The primary with a backup that is ready.
pub fn primary() -> RedundancyState {
    of_role(RedundancyRole::Primary, Phase::Leading)
}

/// A backup that follows and is ready; the last GO was the storm's.
pub fn following(view: &View) -> RedundancyState {
    let go = view.show.cues[2].id;
    RedundancyState {
        together: Some(Together { apart_ms: Some(6), ..Default::default() }),
        last_go: Some(LastGo { cue: go, at: evening() }),
        last_command: Some(LastCommand { what: Commanded::Go(go), at: evening() }),
        ..of_role(RedundancyRole::Backup, Phase::Following)
    }
}

/// The primary, from which the backup has taken over.
pub fn stood_down() -> RedundancyState {
    of_role(RedundancyRole::Primary, Phase::StoodDown)
}

/// The strobe's message and the light desk's.
pub fn unsent(view: &View) -> Arc<Vec<Unsent>> {
    let of = |id: u64, cue: &Cue| Unsent {
        id,
        cue: cue.id,
        name: CueName::of(&view.show, cue),
        message: match &cue.kind {
            CueKind::Osc(osc) => OutgoingMessage::Osc(osc.clone()),
            CueKind::Midi(midi) => OutgoingMessage::Midi(midi.clone()),
            other => panic!("{other:?} sends nothing"),
        },
        at: evening(),
        problem: None,
    };
    Arc::new(vec![of(1, &view.show.cues[1]), of(2, &view.show.cues[3])])
}

/// A backup that is asked where the files are, with what was found in a folder.
pub fn folder_question() -> RedundancyState {
    let trial = Trial {
        folder: "/media/shows/winters-tale".into(),
        suggested: true,
        media: Some("/media/shows/winters-tale/media".into()),
        original: None,
        files: 212,
        here: 208,
        missing: 3,
        different: 1,
        elsewhere: 0,
        bytes: 180_000_000,
        needed: 180_000_000,
        free: Some(90_000_000_000),
        compared: 212,
        done: true,
        error: None,
    };
    let question = FolderQuestion {
        show: "Winter’s Tale".into(),
        files: 212,
        bytes: 9_400_000_000,
        gone: None,
        trial: Some(trial),
        error: None,
    };
    let media = MediaCopy { question: Some(question), ..Default::default() };
    RedundancyState {
        lacks: vec![NotReady::Folder],
        media: Some(media),
        ..of_role(RedundancyRole::Backup, Phase::Preparing)
    }
}

/// Puts `state` into `store`, as if it had just come, with the storm running if `runs`.
pub fn put(store: &mut Store, state: RedundancyState, runs: bool) {
    let show = store.show.as_mut();
    let guided = !state.phase.leads();
    let playing = show.and_then(|show| {
        show.guided = guided;
        Some((show.view.show.cues.get(2)?.id, show.view.show.cues.get(4)?.id))
    });
    let active = playing.filter(|_| runs).map(|(storm, _)| ActiveState {
        cue: storm,
        elapsed: 102.0,
        remaining: Some(64.0),
        progress: 0.6,
        level_db: -6.0,
        rate: 100.0,
        ..Default::default()
    });
    store.state = RunState {
        playhead: playing.map(|(_, next)| next),
        playhead_armed: true,
        active: active.into_iter().collect(),
        redundancy: Arc::new(state),
        ..RunState::default()
    };
}

/// The show as a model, as a computer sees it that is in control or not.
pub fn model(view: View, guided: bool) -> ShowModel {
    ShowModel { guided, ..ShowModel::new(view) }
}
