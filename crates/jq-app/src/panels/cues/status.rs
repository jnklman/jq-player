//! What the cue list shows of a cue besides its fields: the status column (running time, countdowns, duration, target),
//! warnings, chain arrows and the repeat count.

use jq_show::{Cue, CueId, CueKind, GroupMode, Repeat};

use crate::control::control_status;
use crate::cue::{follow_badge, loop_label, pass_label, speed_summary};
use crate::format::{db, midi_message, near_end, running, secs, time};
use crate::i18n::t;
use crate::model::{Active, FadeOut, Following, Progress, RunState, ShowModel};
use crate::problems::{problem_text, timing_text};
use crate::timecode::start_text;

/// The status column of a cue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub text: String,
    /// Shown to the right of `text`: "Paused", "2/5", "Loop".
    pub info: Option<String>,
    /// For a progress bar.
    pub progress: Option<Progress>,
    /// In a loop or vamp, or a live or timecode cue that lasts until it is stopped.
    pub vamp: bool,
    /// Cannot play as set (no file, no target).
    pub bad: bool,
    /// Runs, but its live input is not heard: `info` says so.
    pub dry: bool,
    /// Close to the end (`settings.end_warning`), or fading out.
    pub warn: bool,
    /// The bar shows copying, not playback.
    pub copying: bool,
    pub paused: bool,
    /// The bar shows the silence between two loop passes.
    pub silent: bool,
    /// On its way out: `info` says so.
    pub fading_out: bool,
    /// Its message did not go out from this computer: `info` says so.
    pub held: Option<Held>,
}

/// What became of a MIDI or OSC cue's message on a computer that is not in control, or was not when the cue ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Held back here, as the other computer sends it.
    Back,
    /// The other one may not have sent it either; it waits to be sent or dismissed.
    Unsent,
}

impl Held {
    fn of(cue: CueId, state: &RunState) -> Option<Self> {
        let state = &state.redundancy;
        if state.unsent.iter().any(|unsent| unsent.cue == cue) {
            return Some(Self::Unsent);
        }
        state.held.contains(&cue).then_some(Self::Back)
    }

    fn text(self) -> String {
        match self {
            Self::Back => t!("status.held"),
            Self::Unsent => t!("status.not_sent"),
        }
    }
}

impl Status {
    fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    fn info(mut self, info: Option<String>) -> Self {
        self.info = info;
        self
    }

    fn bad(mut self) -> Self {
        self.bad = true;
        self
    }
}

/// True if the cue (or, for a group, anything in it) plays, fades, waits or sits in a gap. A group runs as well while
/// a chain in it waits to go on.
pub fn is_running(cue: &Cue, state: &RunState) -> bool {
    let id = cue.id;
    let busy = state.active(id).is_some()
        || state.fading(id).is_some()
        || state.gap(id).is_some()
        || state.waiting(id).is_some();
    let runs = |inner: &Cue| is_running(inner, state) || state.following(inner.id).is_some();
    busy || matches!(&cue.kind, CueKind::Group(group) if group.cues.iter().any(runs))
}

/// True while the cue is yet to start by itself: a chain starts it, or its pre-wait counts down.
pub fn is_queued(cue: &Cue, state: &RunState) -> bool {
    !row_running(cue, state) && (state.waiting(cue.id).is_some() || state.following(cue.id).is_some())
}

/// True while a running cue fades out to a stop; a group: all that runs in it, with nothing to come.
fn fading_out(cue: &Cue, state: &RunState) -> bool {
    if let Some(active) = state.active(cue.id) {
        return active.fading_out == Some(FadeOut::Stop);
    }
    let CueKind::Group(group) = &cue.kind else { return false };
    let mut live = group
        .cues
        .iter()
        .filter(|inner| is_running(inner, state) || state.following(inner.id).is_some())
        .peekable();
    live.peek().is_some() && live.all(|inner| fading_out(inner, state))
}

/// True while the cue plays, fades or sits in a gap (a group: anything in it); a pre-wait does not tint the row yet.
pub fn row_running(cue: &Cue, state: &RunState) -> bool {
    let id = cue.id;
    state.active(id).is_some()
        || state.fading(id).is_some()
        || state.gap(id).is_some()
        || cue.is_group() && is_running(cue, state)
}

/// The status column of a cue: while it runs its times, else what it is set to. `live`: it runs; a resting cue's status
/// only reads from the runtime state whether a chain is to start it, and whether its message was held back.
pub fn cue_status(show: &ShowModel, state: &RunState, cue: &Cue, live: bool) -> Status {
    live.then(|| running_status(show, state, cue)).flatten().unwrap_or_else(|| {
        match state.following(cue.id) {
            Some(follow) if !live => queued_status(resting_status(show, state, cue, live), follow),
            _ => {
                let resting = resting_status(show, state, cue, live);
                match Held::of(cue.id, state) {
                    Some(held) => Status { info: Some(held.text()), held: Some(held), ..resting },
                    None => resting,
                }
            }
        }
    })
}

/// The status of a cue a chain starts next: as at rest, with the time until then.
fn queued_status(resting: Status, follow: &Following) -> Status {
    let info = match follow.remaining {
        Some(remaining) => t!("status.follows_in", time = time(Some(remaining))),
        None => t!("status.follows"),
    };
    Status { info: Some(info), paused: follow.paused, ..resting }
}

/// Whether a running live cue should be heard, but its input is not. A paused one is silent anyway.
pub fn is_dry(active: &Active) -> bool {
    !active.paused && active.live.is_some_and(|live| live.dry)
}

/// Whether a live or a timecode cue lasts until it is stopped: it has no time left and nothing to go through. Fading out
/// it has.
pub fn is_endless(active: &Active) -> bool {
    (active.live.is_some() || active.silent) && active.remaining.is_none()
}

/// The time so far of a live or a timecode cue that lasts until it is stopped.
pub fn running_endless(active: &Active) -> Option<String> {
    is_endless(active).then(|| running(active.elapsed, None).0)
}

/// Whether a running cue goes on until it is told otherwise, which tints it: in a loop or vamp, or an endless live or
/// timecode cue, and not on its way out.
pub fn goes_on(active: &Active) -> bool {
    (active.looping || is_endless(active)) && active.fading_out.is_none()
}

fn running_status(show: &ShowModel, state: &RunState, cue: &Cue) -> Option<Status> {
    let id = cue.id;
    if let Some(active) = state.active(id) {
        let dry = is_dry(active);
        let info = if active.paused {
            Some(t!("status.paused"))
        } else if let Some(fade) = active.fading_out {
            Some(match fade {
                FadeOut::Stop => t!("status.fading_out"),
                FadeOut::NextItem => t!("status.next_item"),
            })
        } else if dry {
            Some(t!("status.no_signal"))
        } else if let Some(gap) = active.loop_gap {
            Some(t!("status.loop_gap", time = secs(gap.remaining)))
        } else if active.loading {
            Some(t!("status.loading"))
        } else if let Some(item) = active.item {
            Some(format!("{}/{}", item.index + 1, item.count))
        } else if let Some(pass) = &active.pass {
            Some(pass_label(pass))
        } else if active.looping {
            Some(loop_label(cue))
        } else {
            None
        };
        let fading_out = active.fading_out.is_some();
        return Some(Status {
            text: match running_endless(active) {
                Some(elapsed) => elapsed,
                None => {
                    let (elapsed, remaining) = running(active.elapsed, active.remaining);
                    format!("{elapsed} / \u{2212}{remaining}")
                }
            },
            info,
            progress: Some(state.active_progress(active)),
            dry,
            // On its way out, that is what counts.
            silent: active.loop_gap.is_some() && !fading_out,
            vamp: goes_on(active),
            warn: fading_out || near_end(active.remaining, show.view.settings.end_warning),
            paused: active.paused,
            fading_out,
            ..Status::default()
        });
    }
    if let Some(fading) = state.fading(id) {
        let (elapsed, remaining) = running(fading.elapsed, Some(fading.remaining));
        return Some(Status {
            text: format!("{elapsed} / \u{2212}{remaining}"),
            progress: Some(state.fading_progress(fading)),
            info: fading.paused.then(|| t!("status.paused")),
            paused: fading.paused,
            ..Status::default()
        });
    }
    if let Some(gap) = state.gap(id) {
        let info = if gap.paused {
            t!("status.paused")
        } else {
            format!("{}/{}", gap.next.index + 1, gap.next.count)
        };
        return Some(Status {
            text: t!("status.gap", time = secs(gap.remaining)),
            info: Some(info),
            paused: gap.paused,
            ..Status::default()
        });
    }
    let wait = state.waiting(id)?;
    Some(Status {
        text: t!("status.pre_wait", time = secs(wait.remaining)),
        info: wait.paused.then(|| t!("status.paused")),
        paused: wait.paused,
        ..Status::default()
    })
}

/// A file's length: "1:23", "…" while it is read, "—" when unknown.
fn length(duration: Option<f64>, probing: bool) -> String {
    match duration {
        Some(duration) => time(Some(duration)),
        None if probing => "…".to_owned(),
        None => "—".to_owned(),
    }
}

fn resting_status(show: &ShowModel, state: &RunState, cue: &Cue, live: bool) -> Status {
    let info = show.info(cue.id);
    let missing = info.is_some_and(|info| info.missing);
    let importing = info.is_some_and(|info| info.importing);
    let probing = info.is_some_and(|info| info.probing);
    let duration = info.and_then(|info| info.duration);
    match &cue.kind {
        CueKind::Sound(sound) => {
            if cue.is_placeholder() {
                return Status::text(t!("status.no_file")).info(Some(t!("status.placeholder")));
            }
            if missing {
                return Status::text(t!("status.file_missing")).bad();
            }
            if importing {
                let progress = state.import(&sound.file).unwrap_or(0.0);
                return Status {
                    text: t!("status.copying"),
                    info: Some(format!("{} %", (progress * 100.0).round())),
                    progress: Some(Progress::standing(progress)),
                    copying: true,
                    ..Status::default()
                };
            }
            let speed = Some(speed_summary(&sound.speed)).filter(|speed| !speed.is_empty());
            if sound.loops_on() {
                let label = loop_label(cue);
                let info = match speed {
                    Some(speed) => format!("{label} · {speed}"),
                    None => label,
                };
                return Status::text("∞").info(Some(info));
            }
            Status::text(length(duration, probing)).info(speed)
        }
        CueKind::Live(live) => {
            Status::text(live.length().map_or_else(|| "∞".to_owned(), |secs| length(Some(secs), false)))
        }
        CueKind::Timecode(timecode) => {
            let length = timecode.length().map_or_else(|| "∞".to_owned(), |secs| length(Some(secs), false));
            Status::text(length).info(Some(start_text(timecode.start)))
        }
        CueKind::Wait(wait) => Status::text(secs(wait.duration)),
        CueKind::Group(group) => {
            let mode = match group.mode {
                GroupMode::All => t!("status.simultaneous"),
                GroupMode::Sequence => t!("status.sequential"),
            };
            if live && fading_out(cue, state) {
                return Status {
                    warn: true,
                    fading_out: true,
                    ..Status::text(t!("status.running")).info(Some(t!("status.fading_out")))
                };
            }
            if live && cue.descendants().iter().any(|id| state.active(*id).is_some_and(is_dry)) {
                let info = Some(t!("status.no_signal"));
                return Status { dry: true, ..Status::text(t!("status.running")).info(info) };
            }
            if live && is_running(cue, state) {
                return Status::text(t!("status.running")).info(Some(mode));
            }
            Status {
                bad: missing,
                ..Status::text(t!("status.cues", count = group.cues.len())).info(Some(mode))
            }
        }
        CueKind::Playlist(playlist) => {
            if missing {
                return Status::text(t!("status.file_missing")).bad();
            }
            let speed = speed_summary(&playlist.speed);
            let items = t!("status.items", count = playlist.items.len());
            let titles = if speed.is_empty() { items } else { format!("{items} · {speed}") };
            if importing {
                return Status::text(t!("status.copying")).info(Some(titles));
            }
            let text = if playlist.looping { "∞".to_owned() } else { length(duration, probing) };
            Status::text(text).info(Some(titles))
        }
        CueKind::Midi(midi) => match midi.messages.as_slice() {
            [one] => Status::text(midi_message(one)),
            many => {
                Status { bad: many.is_empty(), ..Status::text(t!("status.messages", count = many.len())) }
            }
        },
        CueKind::Osc(osc) => {
            let device = osc.device.as_ref().and_then(|id| show.view.show.device(id));
            match device {
                None => Status::text(t!("status.no_device")).bad(),
                Some(device) => {
                    let address = osc.messages.first().map_or("–", |message| message.address.as_str());
                    Status::text(format!("→ {} · {address}", device.name))
                }
            }
        }
        CueKind::GoTo(goto) => {
            let Some(target) = goto.target else {
                return Status::text(t!("status.no_target")).bad();
            };
            match show.position(target).and_then(|at| show.cues().get(at)) {
                Some(found) => {
                    let what = if goto.start { t!("status.goto_starts") } else { t!("status.goto_selects") };
                    Status::text(format!("→ {} {}", found.number, found.title)).info(Some(what))
                }
                None => {
                    let text = match show.cue(target) {
                        Some(inner) => t!("status.in_group", number = inner.number),
                        None => t!("status.target_missing"),
                    };
                    Status::text(text).bad()
                }
            }
        }
        _ => {
            let target_missing = info.is_some_and(|info| info.target_missing);
            match control_status(show, cue, target_missing) {
                Some(control) => {
                    Status { text: control.text, info: control.info, bad: control.bad, ..Status::default() }
                }
                None => Status::default(),
            }
        }
    }
}

/// What the cue cannot play as set: a missing file, positions against the file, further problems, the file name's case,
/// the level against the show's limits.
pub fn cue_warnings(show: &ShowModel, cue: &Cue) -> Vec<String> {
    let Some(info) = show.info(cue.id) else {
        return Vec::new();
    };
    let limits = &show.view.show.level_limits;
    let mut warnings: Vec<String> = info.timing.iter().map(timing_text).collect();
    if info.missing {
        let missing = match cue.kind {
            CueKind::Group(_) => t!("status.warn.group_file_missing"),
            _ => t!("status.file_missing"),
        };
        warnings.insert(0, missing);
    }
    warnings.extend(info.problems.iter().map(problem_text));
    if let Some(name) = &info.case_mismatch {
        warnings.push(t!("inspector.notice.case_mismatch", name = name));
    }
    if info.level_silenced {
        warnings.push(t!("status.warn.level_silenced", level = db(Some(limits.min_db))));
    }
    if info.level_capped {
        let level = db(Some(limits.max_db));
        warnings.push(match cue.kind {
            CueKind::Playlist(_) => t!("status.warn.level_capped_items", level = level),
            _ => t!("status.warn.level_capped", level = level),
        });
    }
    warnings
}

/// The label of the chain arrow from `cue` to `next`, if it starts that one by itself.
pub fn chain_arrow(cue: &Cue, next: Option<&Cue>) -> Option<String> {
    (cue.follow.active && next.is_some()).then(|| follow_badge(cue.effective_follow()))
}

/// Whether `next` waits to be started by `cue`: the chain arrow between them is lit.
pub fn chain_waiting(state: &RunState, cue: Option<CueId>, next: Option<CueId>) -> bool {
    let (Some(cue), Some(next)) = (cue, next) else {
        return false;
    };
    state.following.iter().any(|follow| follow.after == cue && follow.cue == next)
}

/// Repeat: passes so far on the playhead cue ("2/3"), else how many ("×3").
pub fn repeat_badge(cue: &Cue, state: &RunState) -> Option<String> {
    let count = match cue.repeat {
        Repeat::Off => return None,
        Repeat::Times(times) if times <= 1 => return None,
        Repeat::Times(times) => times.to_string(),
        Repeat::Forever => "∞".to_owned(),
    };
    match state.repeat {
        Some(repeat) if state.playhead == Some(cue.id) => Some(format!("{}/{count}", repeat.done)),
        _ => Some(format!("×{count}")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use jq_show::{Follow, FollowWhen, SoundCue, WaitCue};

    use super::*;
    use crate::model::{CueInfo, Fading, RepeatState, View};
    use jq_show::TimingIssue;

    fn sound(file: &str) -> Cue {
        Cue::new(CueKind::Sound(SoundCue::new(file)))
    }

    fn model(cues: Vec<Cue>, info: HashMap<CueId, CueInfo>) -> ShowModel {
        let mut view = View::default();
        view.show.cues = cues;
        view.cue_info = info;
        ShowModel::new(view)
    }

    #[test]
    fn resting_cues_say_what_they_are_set_to() {
        let music = sound("a.wav");
        let missing = sound("b.wav");
        let placeholder = sound("");
        let wait = Cue::new(CueKind::Wait(WaitCue { duration: 2.0 }));
        let info = HashMap::from([
            (music.id, CueInfo { duration: Some(83.0), ..CueInfo::default() }),
            (missing.id, CueInfo { missing: true, ..CueInfo::default() }),
        ]);
        let show = model(vec![music, missing, placeholder, wait], info);
        let state = RunState::default();
        let status = |i: usize| cue_status(&show, &state, &show.cues()[i], false);
        assert_eq!(status(0).text, "1:23");
        assert!(status(1).bad && status(1).text == t!("status.file_missing"));
        assert_eq!(status(2).info, Some(t!("status.placeholder")));
        assert_eq!(status(3).text.replace(',', "."), "2.0 s");
    }

    /// On the backup, for as long as the backend says.
    #[test]
    fn a_cue_says_that_its_message_was_held_back() {
        use crate::redundancy::fixtures;
        let view = fixtures::show();
        let (desk, strobe) = (view.show.cues[1].clone(), view.show.cues[3].clone());
        let mut redundancy = fixtures::following(&view);
        redundancy.held = vec![strobe.id];
        let mut state = RunState { redundancy: Arc::new(redundancy.clone()), ..RunState::default() };
        let unsent = fixtures::unsent(&view);
        let show = ShowModel::new(view);
        let held = cue_status(&show, &state, &strobe, false);
        assert_eq!((held.info, held.held), (Some(t!("status.held")), Some(Held::Back)));
        assert!(held.text.contains("PC 4"), "what it sends is still there");
        assert_eq!(cue_status(&show, &state, &desk, false).held, None);
        redundancy.unsent = unsent;
        state.redundancy = Arc::new(redundancy);
        let missed = cue_status(&show, &state, &strobe, false);
        assert_eq!((missed.info, missed.held), (Some(t!("status.not_sent")), Some(Held::Unsent)));
    }

    #[test]
    fn running_cues_show_their_times() {
        let music = sound("a.wav");
        let fade = Cue::new(CueKind::Wait(WaitCue { duration: 5.0 }));
        let state = RunState {
            active: vec![Active {
                cue: music.id,
                elapsed: 5.0,
                remaining: Some(4.0),
                progress: 0.5,
                ..Active::default()
            }],
            fading: vec![Fading {
                cue: fade.id,
                elapsed: 1.0,
                remaining: 4.0,
                progress: 0.2,
                paused: true,
                ..Fading::default()
            }],
            ..RunState::default()
        };
        let show = model(vec![music.clone(), fade.clone()], HashMap::new());
        let status = cue_status(&show, &state, &music, is_running(&music, &state));
        assert_eq!(status.text.replace(',', "."), "5.0 s / \u{2212}4.0 s");
        assert!(status.warn, "within the end warning");
        assert_eq!(status.progress, Some(Progress::standing(0.5)));
        let paused = cue_status(&show, &state, &fade, true);
        assert!(paused.paused && paused.info == Some(t!("status.paused")));
        assert!(row_running(&fade, &state));
    }

    /// Until it is stopped a live cue shows the time so far alone; a duration counts down as a sound does.
    #[test]
    fn a_live_cue_shows_its_time_and_a_missing_signal() {
        let cue = Cue::new(CueKind::Live(jq_show::LiveCue::new("mic")));
        let show = model(vec![cue.clone()], HashMap::new());
        let playing = Active {
            cue: cue.id,
            elapsed: 5.0,
            progress: 1.0,
            live: Some(jq_core::LiveState { dry: false }),
            ..Active::default()
        };
        let status = |active: &Active| {
            let state = RunState { active: vec![active.clone()], ..RunState::default() };
            cue_status(&show, &state, &cue, true)
        };
        let heard = status(&playing);
        assert_eq!((heard.text, heard.info), (time(Some(5.0)), None));
        assert_eq!(heard.progress, Some(Progress::standing(1.0)));
        assert!(heard.vamp && !heard.dry && !heard.warn);
        let timed = status(&Active { remaining: Some(40.0), ..playing.clone() });
        assert!(timed.text.ends_with(&format!("\u{2212}{}", time(Some(40.0)))) && !timed.vamp);
        let fading = Active { remaining: Some(2.0), fading_out: Some(FadeOut::Stop), ..playing.clone() };
        assert!(status(&fading).fading_out && !status(&fading).vamp);
        let dry = Active { live: Some(jq_core::LiveState { dry: true }), ..playing };
        assert_eq!((status(&dry).dry, status(&dry).info), (true, Some(t!("status.no_signal"))));
        // So does a group it runs in, which may be closed.
        let group =
            Cue::new(CueKind::Group(jq_show::GroupCue { cues: vec![cue.clone()], ..Default::default() }));
        let grouped = model(vec![group.clone()], HashMap::new());
        let state = RunState { active: vec![dry.clone()], ..RunState::default() };
        assert!(cue_status(&grouped, &state, &group, true).dry);
        // Paused, nothing is to be heard.
        let paused = status(&Active { paused: true, ..dry });
        assert_eq!((paused.dry, paused.info), (false, Some(t!("status.paused"))));
    }

    #[test]
    fn a_cue_fading_out_to_a_stop_says_so() {
        let music = sound("a.wav");
        let other = sound("b.wav");
        let group = Cue::new(CueKind::Group(jq_show::GroupCue {
            cues: vec![music.clone(), other.clone()],
            ..Default::default()
        }));
        let show = model(vec![group.clone()], HashMap::new());
        let fading = Active {
            cue: music.id,
            remaining: Some(30.0),
            looping: true,
            fading_out: Some(FadeOut::Stop),
            ..Active::default()
        };
        let mut state = RunState { active: vec![fading.clone()], ..RunState::default() };
        let out = cue_status(&show, &state, &music, true);
        assert_eq!(out.info, Some(t!("status.fading_out")));
        assert!(out.fading_out && out.warn && !out.vamp);
        assert_eq!(cue_status(&show, &state, &group, true).info, Some(t!("status.fading_out")));
        // A group in which something plays on, or is still to come, does not end.
        state.following = vec![Following { cue: other.id, after: music.id, ..Following::default() }];
        assert!(!cue_status(&show, &state, &group, true).fading_out);
        state.following.clear();
        state.active.push(Active { cue: other.id, ..Active::default() });
        assert!(!cue_status(&show, &state, &group, true).fading_out);
        // The pause and the next item have their own words.
        state.active = vec![Active { paused: true, ..fading.clone() }];
        assert_eq!(cue_status(&show, &state, &music, true).info, Some(t!("status.paused")));
        state.active = vec![Active { fading_out: Some(FadeOut::NextItem), ..fading }];
        assert_eq!(cue_status(&show, &state, &music, true).info, Some(t!("status.next_item")));
    }

    #[test]
    fn a_cue_a_chain_starts_next_says_when() {
        let next = sound("b.wav");
        let group =
            Cue::new(CueKind::Group(jq_show::GroupCue { cues: vec![next.clone()], ..Default::default() }));
        let info = HashMap::from([(next.id, CueInfo { duration: Some(83.0), ..CueInfo::default() })]);
        let show = model(vec![next.clone()], info);
        let mut state = RunState::default();
        assert!(!is_queued(&next, &state) && !is_running(&group, &state));
        state.following = vec![Following { cue: next.id, remaining: Some(4.0), ..Following::default() }];
        let status = |state: &RunState| cue_status(&show, state, &next, is_running(&next, state));
        assert!(is_queued(&next, &state) && !row_running(&next, &state));
        assert!(is_running(&group, &state), "its chain goes on");
        assert_eq!(status(&state).text, "1:23", "still its length");
        assert_eq!(status(&state).info, Some(t!("status.follows_in", time = time(Some(4.0)))));
        state.following[0].remaining = None;
        state.following[0].paused = true;
        assert_eq!(status(&state).info, Some(t!("status.follows")));
        assert!(status(&state).paused);
        // Playing already, that is what counts.
        state.active = vec![Active { cue: next.id, ..Active::default() }];
        assert!(!is_queued(&next, &state));
        assert_eq!(status(&state).info, None);
        // A pre-wait counts as well.
        let waiting = crate::model::Waiting { cue: next.id, ..Default::default() };
        assert!(is_queued(&next, &RunState { waiting: vec![waiting], ..RunState::default() }));
    }

    #[test]
    fn warnings_arrows_and_repeat() {
        let mut music = sound("a.wav");
        music.follow = Follow::new(FollowWhen::Start);
        music.repeat = Repeat::Times(3);
        let next = sound("b.wav");
        let info = HashMap::from([(
            music.id,
            CueInfo {
                missing: true,
                timing: vec![TimingIssue::EndPastFile],
                level_capped: true,
                ..CueInfo::default()
            },
        )]);
        let show = model(vec![music.clone(), next.clone()], info);
        let warnings = cue_warnings(&show, &music);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(warnings[0], t!("status.file_missing"));
        assert_eq!(chain_arrow(&music, Some(&next)), Some(t!("follow.badge_start")));
        assert_eq!(chain_arrow(&music, None), None);
        assert_eq!(chain_arrow(&next, Some(&music)), None);
        let mut state = RunState::default();
        assert!(!chain_waiting(&state, Some(music.id), Some(next.id)));
        state.following.push(Following { cue: next.id, after: music.id, ..Following::default() });
        assert!(chain_waiting(&state, Some(music.id), Some(next.id)));
        assert_eq!(repeat_badge(&music, &state), Some("×3".to_owned()));
        state.playhead = Some(music.id);
        state.repeat = Some(RepeatState { done: 1, count: Some(3) });
        assert_eq!(repeat_badge(&music, &state), Some("1/3".to_owned()));
        assert_eq!(repeat_badge(&next, &state), None);
    }
}
