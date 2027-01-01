//! Values the editor never stores but a show file edited by hand can hold:
//! negative times, a pan out of range, a bus the show does not have.
//! Playback copes with each on its own; these warnings say what it does.

use serde::Serialize;

use crate::bus::{BusSend, MAX_BUSSES};
use crate::effect::{Effect, EffectCue, MAX_EFFECTS};
use crate::input::MAX_INPUTS;
use crate::model::{
    Cue, CueKind, LevelLimits, PAN_RANGE, RATE_MAX, RATE_MIN, RATE_STEP_MAX, SecondTrigger, Show,
    TRANSPOSE_MAX, VolumeAction, VolumeCue,
};

/// A time field a hand-edited show file can hold a negative value in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeField {
    PreWait,
    FollowTime,
    Start,
    FadeIn,
    FadeOut,
    Gap,
    Duration,
    FadeDuration,
    StartFrom,
    Crossfade,
    Wait,
}

/// What is wrong with a cue's values (the UI words it). `item`: of a
/// playlist item's overrides, counted from 1.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValueIssue {
    /// Counts as 0.
    Negative { field: TimeField, item: Option<usize> },
    /// Will be limited to −1…+1.
    PanRange { item: Option<usize> },
    /// Will be limited to `min`–`max` %.
    RateRange { item: Option<usize>, min: f64, max: f64 },
    /// Will be limited to ±`max` semitones.
    TransposeRange { item: Option<usize>, max: f64 },
    /// The show has no such bus: plays on the main one.
    BusUnknown { bus: String },
    /// The show has more than the `max` busses that can be mixed, and `bus`
    /// (its name) is one too many: the cue is silent there.
    BusBeyondLimit { bus: String, max: usize },
    /// How loud the cue goes to `bus` (its name) will be limited to
    /// `min`–`max` dB.
    SendRange { bus: String, min: f64, max: f64 },
    /// A volume cue fades the send to a bus the show does not have: nothing
    /// changes there.
    FadeBusUnknown { bus: String },
    /// The step by which a volume cue changes the send to `bus` (its name)
    /// will be limited to ±`max` dB.
    SendStepRange { bus: String, max: f64 },
    /// A volume cue that fades neither its targets' level nor a send.
    FadesNothing,
    /// The level of `bus` (its name), which the cue goes to, will be limited
    /// to `min`–`max` dB.
    BusRange { bus: String, min: f64, max: f64 },
    /// The show has no such input (a live cue's; empty: none is chosen): the
    /// cue runs in silence.
    InputUnknown { input: String },
    /// The show has more than the `max` inputs that can be played, and
    /// `input` (its name) is one too many: the cue runs in silence.
    InputBeyondLimit { input: String, max: usize },
    /// An effect cue that holds no effect, or leaves all of them alone.
    ChangesNoEffect,
    /// With what an effect cue adds, a target of it (or the bus) would have
    /// more than the `max` effects there is room for: some are not added.
    NoRoomForEffects { max: usize },
    /// An effect that is on goes by the level of a bus the show does not
    /// have (its id; empty: none is chosen): it lowers nothing.
    SideChainUnknown { bus: String },
    /// An effect goes by the level of `bus` (its name), which is one of more
    /// than the `max` that can be mixed: it lowers nothing.
    SideChainBeyondLimit { bus: String, max: usize },
    /// "Next item" on a second trigger of a cue that is no playlist.
    NextItemOnlyPlaylist,
}

/// What is wrong with the cue's values.
pub fn check_values(cue: &Cue, show: &Show) -> Vec<ValueIssue> {
    let mut issues = Vec::new();
    let mut negative = |value: f64, field: TimeField| {
        if value < 0.0 {
            issues.push(ValueIssue::Negative { field, item: None });
        }
    };
    negative(cue.pre_wait, TimeField::PreWait);
    negative(cue.follow.when.secs().unwrap_or(0.0), TimeField::FollowTime);
    let pan = match &cue.kind {
        CueKind::Sound(s) => {
            negative(s.start, TimeField::Start);
            negative(s.fade_in, TimeField::FadeIn);
            negative(s.fade_out, TimeField::FadeOut);
            speed_issues(s.speed.rate, s.speed.transpose, None, &mut issues);
            Some(s.pan)
        }
        CueKind::Live(l) => {
            negative(l.duration.unwrap_or(0.0), TimeField::Duration);
            negative(l.fade_in, TimeField::FadeIn);
            negative(l.fade_out, TimeField::FadeOut);
            if show.input(&l.input).is_none() {
                issues.push(ValueIssue::InputUnknown { input: l.input.clone() });
            } else if !show.playable_inputs().contains(&l.input.as_str()) {
                let input = show.input_name(&l.input).to_owned();
                issues.push(ValueIssue::InputBeyondLimit { input, max: MAX_INPUTS });
            }
            Some(l.pan)
        }
        CueKind::Timecode(t) => {
            negative(t.duration.unwrap_or(0.0), TimeField::Duration);
            None
        }
        CueKind::Playlist(p) => {
            negative(p.fade_in, TimeField::FadeIn);
            negative(p.fade_out, TimeField::FadeOut);
            negative(p.gap, TimeField::Gap);
            speed_issues(p.speed.rate, p.speed.transpose, None, &mut issues);
            // Overridden values of single items, by number.
            for (i, o) in p.items.iter().map(|item| &item.overrides).enumerate() {
                let item = Some(i + 1);
                let times = [
                    (Some(o.start), TimeField::Start),
                    (o.fade_in, TimeField::FadeIn),
                    (o.fade_out, TimeField::FadeOut),
                ];
                for (value, field) in times {
                    if value.is_some_and(|v| v < 0.0) {
                        issues.push(ValueIssue::Negative { field, item });
                    }
                }
                speed_issues(o.rate.unwrap_or(100.0), o.transpose.unwrap_or(0.0), item, &mut issues);
                if o.pan.is_some_and(|pan| !PAN_RANGE.contains(&pan)) {
                    issues.push(ValueIssue::PanRange { item });
                }
            }
            Some(p.pan)
        }
        CueKind::Rate(r) => {
            negative(r.duration, TimeField::Duration);
            let (rate, transpose) = (r.rate, r.transpose.unwrap_or(0.0));
            if r.relative {
                let max = RATE_STEP_MAX;
                if rate.is_some_and(|step| !(-max..=max).contains(&step)) {
                    issues.push(ValueIssue::RateRange { item: None, min: -max, max });
                }
                speed_issues(100.0, transpose, None, &mut issues);
            } else {
                speed_issues(rate.unwrap_or(100.0), transpose, None, &mut issues);
            }
            None
        }
        CueKind::Volume(f) => {
            negative(f.duration.unwrap_or(0.0), TimeField::FadeDuration);
            fade_issues(f, show, &mut issues);
            None
        }
        CueKind::Pan(p) => {
            negative(p.duration, TimeField::Duration);
            Some(p.pan)
        }
        CueKind::Effect(e) => {
            negative(e.duration, TimeField::Duration);
            effect_issues(cue, e, show, &mut issues);
            None
        }
        CueKind::Reset(r) => {
            negative(r.duration, TimeField::Duration);
            None
        }
        CueKind::StartStop(c) => {
            negative(c.from.unwrap_or(0.0), TimeField::StartFrom);
            negative(c.fade_in.unwrap_or(0.0), TimeField::FadeIn);
            None
        }
        CueKind::Position(p) => {
            negative(p.crossfade_ms, TimeField::Crossfade);
            None
        }
        CueKind::Wait(w) => {
            negative(w.duration, TimeField::Wait);
            None
        }
        _ => None,
    };
    if pan.is_some_and(|pan| !PAN_RANGE.contains(&pan)) {
        issues.push(ValueIssue::PanRange { item: None });
    }
    for send in cue.kind.busses().unwrap_or_default() {
        bus_issues(send, show, &mut issues);
    }
    side_chain_issues(cue, show, &mut issues);
    if cue.second_trigger == SecondTrigger::NextItem && !matches!(cue.kind, CueKind::Playlist(_)) {
        issues.push(ValueIssue::NextItemOnlyPlaylist);
    }
    issues
}

fn bus_issues(send: &BusSend, show: &Show, issues: &mut Vec<ValueIssue>) {
    let bus = show.bus(&send.bus);
    if bus.is_none() {
        issues.push(ValueIssue::BusUnknown { bus: send.bus.clone() });
    }
    issues.extend(beyond_limit(send, show));
    if !BusSend::RANGE.contains(&send.level_db) {
        issues.push(send_range(send, show));
    }
    // Like a cue's volume: above the maximum it is capped, below the minimum it is silent without being set to that.
    let limits = show.level_limits.of_busses();
    if let Some(bus) = bus.filter(|bus| limits.caps(bus.level_db, 0.0) || limits.silences(bus.level_db)) {
        let LevelLimits { min_db: min, max_db: max } = limits;
        issues.push(ValueIssue::BusRange { bus: bus.name.clone(), min, max });
    }
}

/// What is wrong with the sends a volume cue fades.
fn fade_issues(fade: &VolumeCue, show: &Show, issues: &mut Vec<ValueIssue>) {
    let sends = fade.faded_sends();
    if sends.is_empty() && fade.can_fade_sends() && !fade.fades_level() {
        issues.push(ValueIssue::FadesNothing);
    }
    for send in sends {
        if show.bus(&send.bus).is_none() {
            issues.push(ValueIssue::FadeBusUnknown { bus: send.bus.clone() });
        }
        issues.extend(beyond_limit(send, show));
        if !fade.send_range().contains(&send.level_db) {
            issues.push(match fade.action {
                VolumeAction::FadeBy => {
                    let bus = show.bus_name(&send.bus).to_owned();
                    ValueIssue::SendStepRange { bus, max: VolumeCue::STEP_DB }
                }
                VolumeAction::FadeTo | VolumeAction::FadeOut => send_range(send, show),
            });
        }
    }
}

/// An effect cue that changes nothing, or adds more effects than a target of it has room for.
fn effect_issues(cue: &Cue, effect: &EffectCue, show: &Show, issues: &mut Vec<ValueIssue>) {
    if effect.changes_nothing() {
        issues.push(ValueIssue::ChangesNoEffect);
    }
    if show.target_chains(cue).into_iter().any(|own| !effect.fits(own)) {
        issues.push(ValueIssue::NoRoomForEffects { max: MAX_EFFECTS });
    }
}

/// Effects of the cue, or of the state an effect cue brings about, that go by a bus which is not mixed: each bus once.
fn side_chain_issues(cue: &Cue, show: &Show, issues: &mut Vec<ValueIssue>) {
    let effects: Vec<&Effect> = match &cue.kind {
        CueKind::Effect(effect) => effect.included().into_iter().map(|(_, effect)| effect).collect(),
        kind => kind.effects().unwrap_or_default().iter().collect(),
    };
    for bus in effects.iter().filter(|effect| !effect.off).filter_map(|effect| effect.kind.side_chain()) {
        let issue = if show.bus(bus).is_none() {
            ValueIssue::SideChainUnknown { bus: bus.to_owned() }
        } else if is_beyond_limit(bus, show) {
            ValueIssue::SideChainBeyondLimit { bus: show.bus_name(bus).to_owned(), max: MAX_BUSSES }
        } else {
            continue;
        };
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    }
}

/// Whether the bus is one the show has but cannot mix any more.
fn is_beyond_limit(bus: &str, show: &Show) -> bool {
    show.busses.len() >= MAX_BUSSES
        && show.bus(bus).is_some()
        && !show.mixed_busses().iter().any(|(id, _)| *id == bus)
}

fn beyond_limit(send: &BusSend, show: &Show) -> Option<ValueIssue> {
    is_beyond_limit(&send.bus, show)
        .then(|| ValueIssue::BusBeyondLimit { bus: show.bus_name(&send.bus).to_owned(), max: MAX_BUSSES })
}

fn send_range(send: &BusSend, show: &Show) -> ValueIssue {
    let (min, max) = BusSend::RANGE.into_inner();
    ValueIssue::SendRange { bus: show.bus_name(&send.bus).to_owned(), min, max }
}

fn speed_issues(rate: f64, transpose: f64, item: Option<usize>, issues: &mut Vec<ValueIssue>) {
    if !(RATE_MIN..=RATE_MAX).contains(&rate) {
        issues.push(ValueIssue::RateRange { item, min: RATE_MIN, max: RATE_MAX });
    }
    if !(-TRANSPOSE_MAX..=TRANSPOSE_MAX).contains(&transpose) {
        issues.push(ValueIssue::TransposeRange { item, max: TRANSPOSE_MAX });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FollowWhen, SoundCue};
    use ValueIssue::*;

    const RATE: ValueIssue = RateRange { item: None, min: RATE_MIN, max: RATE_MAX };
    const TRANSPOSE: ValueIssue = TransposeRange { item: None, max: TRANSPOSE_MAX };
    const PAN: ValueIssue = PanRange { item: None };

    fn negative(field: TimeField) -> ValueIssue {
        Negative { field, item: None }
    }

    #[test]
    fn hand_edited_item_overrides_are_reported_by_number() {
        let show = Show::default();
        let mut p = crate::model::PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        let o = crate::model::ItemOverrides {
            start: -2.0,
            fade_in: Some(-1.0),
            rate: Some(10.0),
            pan: Some(2.0),
            ..Default::default()
        };
        p.items[1].overrides = o;
        let issues = check_values(&Cue::new(CueKind::Playlist(p)), &show);
        let item = Some(2);
        assert_eq!(
            issues,
            [
                Negative { field: TimeField::Start, item },
                Negative { field: TimeField::FadeIn, item },
                RateRange { item, min: RATE_MIN, max: RATE_MAX },
                PanRange { item },
            ]
        );
    }

    #[test]
    fn next_item_on_a_sound_cue_is_reported() {
        let show = Show::default();
        let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        cue.second_trigger = SecondTrigger::NextItem;
        assert_eq!(check_values(&cue, &show), [NextItemOnlyPlaylist]);
        let mut list = Cue::new(CueKind::Playlist(crate::model::PlaylistCue::new(vec!["a.wav".into()])));
        list.second_trigger = SecondTrigger::NextItem;
        assert!(check_values(&list, &show).is_empty());
    }

    #[test]
    fn a_live_cues_values_and_input_are_reported() {
        use crate::input::{Input, LiveCue};
        let mut show = Show { inputs: vec![Input::new("mic", "Mic")], ..Show::default() };
        let check = |show: &Show, live: LiveCue| check_values(&Cue::new(CueKind::Live(live)), show);
        assert!(check(&show, LiveCue::new("mic")).is_empty());
        let live = LiveCue {
            duration: Some(-1.0),
            fade_in: -1.0,
            fade_out: -1.0,
            pan: 2.0,
            busses: vec![BusSend::new("gone")],
            ..LiveCue::new("line")
        };
        assert_eq!(
            check(&show, live),
            [
                negative(TimeField::Duration),
                negative(TimeField::FadeIn),
                negative(TimeField::FadeOut),
                InputUnknown { input: "line".into() },
                PAN,
                BusUnknown { bus: "gone".into() },
            ]
        );
        assert_eq!(check(&show, LiveCue::new("")), [InputUnknown { input: String::new() }]);
        show.inputs.extend((1..=MAX_INPUTS).map(|i| Input::new(format!("in{i}"), format!("In {i}"))));
        assert!(check(&show, LiveCue::new(format!("in{}", MAX_INPUTS - 1))).is_empty());
        let beyond = InputBeyondLimit { input: format!("In {MAX_INPUTS}"), max: MAX_INPUTS };
        assert_eq!(check(&show, LiveCue::new(format!("in{MAX_INPUTS}"))), [beyond]);
    }

    #[test]
    fn hand_edited_values_are_reported() {
        let show = Show::default();
        let fine = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        assert!(check_values(&fine, &show).is_empty());

        let mut s = SoundCue { start: -5.0, fade_in: -2.0, pan: -3.0, ..SoundCue::new("a.wav") };
        s.speed.rate = 300.0;
        s.speed.transpose = -13.0;
        s.busses = vec![BusSend::new("gone")];
        let mut cue = Cue::new(CueKind::Sound(s));
        cue.pre_wait = -3.0;
        assert_eq!(
            check_values(&cue, &show),
            [
                negative(TimeField::PreWait),
                negative(TimeField::Start),
                negative(TimeField::FadeIn),
                RATE,
                TRANSPOSE,
                PAN,
                BusUnknown { bus: "gone".into() },
            ]
        );
    }

    #[test]
    fn hand_edited_sends_and_busses_are_reported() {
        use crate::bus::Bus;
        use crate::model::SILENCE_DB;
        let send = |bus: &str, level_db| BusSend { bus: bus.into(), level_db };
        let mut show = Show::default();
        show.busses.push(Bus::new("foyer", "Foyer"));
        let check = |show: &Show, busses: Vec<BusSend>| {
            check_values(&Cue::new(CueKind::Sound(SoundCue { busses, ..SoundCue::new("a.wav") })), show)
        };
        let range =
            |bus: &str| SendRange { bus: bus.into(), min: *BusSend::RANGE.start(), max: BusSend::MAX_DB };
        assert!(check(&show, vec![send("main", 12.0), send("foyer", SILENCE_DB)]).is_empty());
        assert_eq!(
            check(&show, vec![send("foyer", 12.5), send("a", 0.0), send("main", -121.0), send("b", 13.0)]),
            [
                range("Foyer"),
                BusUnknown { bus: "a".into() },
                range("Main"),
                BusUnknown { bus: "b".into() },
                range("b"),
            ]
        );

        let main = || vec![send("main", 0.0)];
        for (level, reported) in
            [(0.0, false), (6.0, false), (6.5, true), (-59.0, false), (-60.0, true), (SILENCE_DB, false)]
        {
            show.busses[0].level_db = level;
            let issue = BusRange { bus: "Main".into(), min: -60.0, max: 6.0 };
            assert_eq!(check(&show, main()), if reported { vec![issue] } else { vec![] }, "{level}");
        }
        assert!(check(&show, vec![send("foyer", 0.0)]).is_empty(), "not its bus");
        // A show that keeps its cues below 0 dB leaves the busses there.
        show.level_limits = LevelLimits { max_db: -10.0, min_db: -60.0 };
        show.busses[0].level_db = 0.0;
        assert!(check(&show, main()).is_empty());
    }

    fn volume(action: VolumeAction, keep_level: bool, sends: Vec<BusSend>) -> VolumeCue {
        use crate::model::{AllKeyword, ControlKind, Targets};
        let kind = CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All));
        let CueKind::Volume(volume) = kind else { panic!() };
        VolumeCue { action, keep_level, sends, ..volume }
    }

    #[test]
    fn hand_edited_sends_of_a_volume_cue_are_reported() {
        use crate::bus::Bus;
        use crate::model::{SILENCE_DB, Targets};
        use VolumeAction::{FadeBy, FadeOut, FadeTo};
        let send = |bus: &str, level_db| BusSend { bus: bus.into(), level_db };
        let mut show = Show::default();
        // Its own level is no matter of the fade.
        show.busses.push(Bus { level_db: 30.0, ..Bus::new("foyer", "Foyer") });
        let check = |volume: VolumeCue| check_values(&Cue::new(CueKind::Volume(volume)), &show);
        let range = SendRange { bus: "Foyer".into(), min: SILENCE_DB, max: BusSend::MAX_DB };
        let step = SendStepRange { bus: "Foyer".into(), max: VolumeCue::STEP_DB };
        let unknown = || FadeBusUnknown { bus: "a".into() };

        assert!(check(volume(FadeTo, true, vec![send("main", 12.0), send("foyer", SILENCE_DB)])).is_empty());
        assert_eq!(
            check(volume(FadeTo, false, vec![send("foyer", 12.5), send("a", 0.0)])),
            [range, unknown()]
        );
        assert!(check(volume(FadeBy, true, vec![send("foyer", 20.0)])).is_empty(), "a step");
        assert_eq!(
            check(volume(FadeBy, true, vec![send("a", 0.0), send("foyer", -125.0)])),
            [unknown(), step]
        );

        for action in [FadeTo, FadeBy] {
            assert_eq!(check(volume(action, true, vec![])), [FadesNothing]);
            assert!(check(volume(action, false, vec![])).is_empty());
        }
        // Where it fades none, whatever is left over.
        let left = || vec![send("a", 50.0)];
        assert!(check(volume(FadeOut, true, left())).is_empty());
        let targets = Targets::BusFader { bus_fader: "main".into() };
        for sends in [left(), vec![]] {
            assert!(check(VolumeCue { targets: targets.clone(), ..volume(FadeTo, true, sends) }).is_empty());
        }
    }

    #[test]
    fn busses_beyond_the_limit_are_reported() {
        use crate::bus::Bus;
        let mut show = Show::default();
        show.busses.extend((1..=MAX_BUSSES).map(|i| Bus::new(format!("b{i}"), format!("Bus {i}"))));
        let check = |bus: String| {
            let sound = SoundCue { busses: vec![BusSend::new(bus)], ..SoundCue::new("a.wav") };
            check_values(&Cue::new(CueKind::Sound(sound)), &show)
        };
        assert!(check(format!("b{}", MAX_BUSSES - 1)).is_empty());
        let beyond = BusBeyondLimit { bus: format!("Bus {MAX_BUSSES}"), max: MAX_BUSSES };
        assert_eq!(check(format!("b{MAX_BUSSES}")), std::slice::from_ref(&beyond));
        let fade = volume(VolumeAction::FadeTo, true, vec![BusSend::new(format!("b{MAX_BUSSES}"))]);
        assert_eq!(check_values(&Cue::new(CueKind::Volume(fade)), &show), [beyond]);
    }

    #[test]
    fn hand_edited_control_cues_are_reported() {
        use crate::model::{ControlKind, PreviousKeyword, Targets, WaitCue};
        let show = Show::default();
        let control = |kind, edit: fn(&mut CueKind)| {
            let mut kind = CueKind::control(kind, Targets::Previous(PreviousKeyword::Previous));
            edit(&mut kind);
            check_values(&Cue::new(kind), &show)
        };

        assert!(control(ControlKind::Rate, |_| {}).is_empty(), "new cues are fine");
        assert_eq!(
            control(ControlKind::Rate, |k| if let CueKind::Rate(r) = k {
                (r.duration, r.rate, r.transpose) = (-1.0, Some(200.0), Some(20.0));
            }),
            [negative(TimeField::Duration), RATE, TRANSPOSE]
        );
        assert!(
            control(ControlKind::Rate, |k| if let CueKind::Rate(r) = k {
                (r.relative, r.rate) = (true, Some(-5.0));
            })
            .is_empty(),
            "a step"
        );
        assert_eq!(
            control(ControlKind::Rate, |k| if let CueKind::Rate(r) = k {
                (r.relative, r.rate) = (true, Some(120.0));
            }),
            [RateRange { item: None, min: -RATE_STEP_MAX, max: RATE_STEP_MAX }]
        );
        assert_eq!(
            control(ControlKind::Volume, |k| if let CueKind::Volume(v) = k {
                v.duration = Some(-2.0);
            }),
            [negative(TimeField::FadeDuration)]
        );
        assert_eq!(
            control(ControlKind::Pan, |k| if let CueKind::Pan(p) = k {
                (p.duration, p.pan) = (-1.0, 1.5);
            }),
            [negative(TimeField::Duration), PAN]
        );
        assert_eq!(
            control(ControlKind::Reset, |k| if let CueKind::Reset(r) = k {
                r.duration = -1.0;
            }),
            [negative(TimeField::Duration)]
        );
        assert_eq!(
            control(ControlKind::StartStop, |k| if let CueKind::StartStop(s) = k {
                s.from = Some(-4.0);
            }),
            [negative(TimeField::StartFrom)]
        );
        assert_eq!(
            control(ControlKind::Position, |k| if let CueKind::Position(p) = k {
                p.crossfade_ms = -10.0;
            }),
            [negative(TimeField::Crossfade)]
        );
        let mut wait = Cue::new(CueKind::Wait(WaitCue { duration: -1.0 }));
        wait.follow = crate::model::Follow::new(FollowWhen::After { secs: -2.0 });
        assert_eq!(check_values(&wait, &show), [negative(TimeField::FollowTime), negative(TimeField::Wait)]);
    }

    #[test]
    fn hand_edited_playlists_are_reported() {
        let show = Show::default();
        let mut p = crate::model::PlaylistCue::new(vec!["a.wav".into()]);
        (p.fade_out, p.gap, p.pan, p.busses) = (-1.0, -2.0, -1.5, vec![BusSend::new("gone")]);
        p.speed.transpose = 13.0;
        assert_eq!(
            check_values(&Cue::new(CueKind::Playlist(p)), &show),
            [
                negative(TimeField::FadeOut),
                negative(TimeField::Gap),
                TRANSPOSE,
                PAN,
                BusUnknown { bus: "gone".into() },
            ]
        );
    }
}
