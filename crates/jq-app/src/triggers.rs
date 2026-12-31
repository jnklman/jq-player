//! The triggers among the marks of a sound cue or a playlist's item: how they look on its waveforms, what they are called, what is wrong with one,
//! and changes to one of them by its id. The waveform dialog and the inspector show and edit them with this.

use std::collections::HashMap;

use gpui_kit::{App, Entity, SharedString, Window};
use jq_show::{
    CueId, CueStart, Mark, MarkPlace, MarkTrigger, Passes, Repeat, Show, SoundCue, TimingIssue, TriggerId,
    check_timing, color_value, round_ms, sort_marks,
};

use jq_backend::session::{CueProblem, Problem};

use crate::cue::{own_title, picker_name, type_color};
use crate::format::position;
use crate::i18n::t;
use crate::problems::{problem_text, timing_text};
use crate::theme::color;
use crate::widgets::TextField;

/// What a waveform shows of a trigger besides its place.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggerLook {
    /// The colour of the cue it starts, else that of the cue's type; grey while none is chosen, red where it is missing.
    pub colour: u32,
    /// The cue it starts, as pickers name it; `None` while none is chosen.
    pub cue: Option<SharedString>,
}

impl Default for TriggerLook {
    fn default() -> Self {
        Self { colour: color::MUTED_FOREGROUND, cue: None }
    }
}

impl TriggerLook {
    pub fn of(show: &Show, trigger: &MarkTrigger) -> Self {
        if trigger.starts.is_none() {
            return Self::default();
        }
        let Some(cue) = show.started_by(trigger) else {
            return Self { colour: color::STOP_SOFT, cue: Some(t!("board.cue_deleted").into()) };
        };
        let own = cue.color.as_deref().and_then(color_value);
        // One of its own has no number, so its title stands alone.
        let name = if trigger.own_cue().is_some() { own_title(cue) } else { picker_name(cue) };
        Self { colour: own.unwrap_or_else(|| type_color(&cue.kind)), cue: Some(name.into()) }
    }

    /// What the trigger at `at` is called: with its time and what it starts.
    pub fn name(&self, at: f64) -> String {
        let trigger = t!("wave.trigger_at", time = position(at));
        match &self.cue {
            Some(cue) => format!("{trigger} · {cue}"),
            None => trigger,
        }
    }
}

/// The looks of a cue's triggers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriggerLooks(HashMap<TriggerId, TriggerLook>);

impl TriggerLooks {
    pub fn of(show: &Show, marks: &[Mark]) -> Self {
        let triggers = marks.iter().filter_map(Mark::as_trigger);
        Self(triggers.map(|trigger| (trigger.id, TriggerLook::of(show, trigger))).collect())
    }

    pub fn get(&self, trigger: &MarkTrigger) -> TriggerLook {
        self.0.get(&trigger.id).cloned().unwrap_or_default()
    }
}

/// Whether the passes of a trigger at `at` count: in a loop or vamp. `file_secs` is the file's length, if known.
pub fn has_passes(sound: &SoundCue, at: f64, file_secs: Option<f64>) -> bool {
    sound.repeat_at(at, file_secs.unwrap_or(f64::INFINITY)) != Repeat::Off
}

/// Whether a timing issue is about a trigger.
pub fn is_trigger_issue(issue: &TimingIssue) -> bool {
    matches!(issue, TimingIssue::TriggerOutside { .. } | TimingIssue::TriggerPassNever { .. })
}

/// What is wrong with the trigger `mark` of cue `id`, played as `sound` (as it is edited, also not in the show yet); of a
/// playlist that is its item at place `item`. That it starts nothing yet is not told: its picker says so.
pub fn problems(
    show: &Show,
    id: CueId,
    item: Option<usize>,
    sound: &SoundCue,
    file_secs: Option<f64>,
    mark: &Mark,
) -> Vec<String> {
    let Some(trigger) = mark.as_trigger() else { return Vec::new() };
    let mut found = Vec::new();
    if trigger.starts.is_some() && show.started_by(trigger).is_none() {
        found.push(CueProblem::TriggerDeleted { place: MarkPlace { item, at: mark.at } });
    }
    if show.lead_back(id, std::iter::once(trigger)) {
        found.push(CueProblem::TriggerCircle);
    }
    let alone = SoundCue { marks: vec![mark.clone()], ..sound.clone() };
    let timing = check_timing(&alone, file_secs.unwrap_or(f64::INFINITY));
    let timing = timing.iter().filter(|issue| is_trigger_issue(issue)).map(timing_text);
    found.into_iter().map(|problem| problem_text(&Problem::Cue(problem))).chain(timing).collect()
}

/// The cue of the list a trigger starts.
pub fn linked(trigger: &MarkTrigger) -> Option<CueId> {
    match trigger.starts {
        Some(CueStart::Link(cue)) => Some(cue),
        Some(CueStart::Own(_)) | None => None,
    }
}

/// Changes trigger `id` among `marks`; one that is gone is left.
pub fn change(marks: &mut [Mark], id: TriggerId, change: impl FnOnce(&mut MarkTrigger)) {
    if let Some(trigger) = marks.iter_mut().filter_map(Mark::as_trigger_mut).find(|own| own.id == id) {
        change(trigger);
    }
}

/// Puts trigger `id` among `marks` at `at`, and them in order.
pub fn put_at(marks: &mut [Mark], id: TriggerId, at: f64) {
    let is_it = |mark: &&mut Mark| mark.as_trigger().is_some_and(|own| own.id == id);
    if let Some(mark) = marks.iter_mut().find(is_it) {
        mark.at = round_ms(at);
        sort_marks(marks);
    }
}

/// Takes trigger `id` out of `marks`.
pub fn remove(marks: &mut Vec<Mark>, id: TriggerId) {
    marks.retain(|mark| mark.as_trigger().is_none_or(|own| own.id != id));
}

/// The field for the passes of trigger `trigger`, empty for every one. A text that is no list of passes puts the old ones
/// back.
pub fn passes_field(
    trigger: &MarkTrigger,
    locked: bool,
    set: impl Fn(Passes, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextField> {
    let key = SharedString::from(format!("trigger-passes-{}", trigger.id.0));
    let field =
        window.use_keyed_state(key, cx, |window, cx| TextField::new(t!("triggers.passes"), window, cx));
    field.update(cx, |field, cx| {
        field.set_name(t!("triggers.passes"), cx);
        field.on_change(move |typed, window, cx| {
            if let Some(passes) = Passes::parse(&typed) {
                set(passes, cx);
            }
            // Also shows the list as it is kept, or the old one.
            window.refresh();
        });
        field.configure(t!("triggers.every_pass"), false, window, cx);
        field.show(&trigger.passes.to_string(), locked, window, cx);
    });
    field
}

#[cfg(test)]
mod tests {
    use jq_show::{Cue, CueKind, WaitCue};

    use super::*;

    fn wait() -> Cue {
        let cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        Cue { number: "7".into(), title: "Lights".into(), ..cue }
    }

    fn trigger(mark: &Mark) -> &MarkTrigger {
        mark.as_trigger().unwrap()
    }

    #[test]
    fn a_trigger_looks_like_the_cue_it_starts() {
        let (plain, mut tinted) = (wait(), wait());
        tinted.color = Some("#ff8800".into());
        let marks = [None, Some(plain.id), Some(tinted.id), Some(CueId::new())]
            .map(|cue| Mark::trigger(5.0, cue.map(CueStart::Link)));
        let show = Show { cues: vec![plain, tinted], ..Show::default() };
        let looks = TriggerLooks::of(&show, &marks);
        let found = marks.each_ref().map(|mark| looks.get(trigger(mark)));
        assert_eq!(
            found.each_ref().map(|look| look.colour),
            [color::MUTED_FOREGROUND, color::FG_2, 0xff8800, color::STOP_SOFT]
        );
        assert_eq!(found[0].name(5.0), t!("wave.trigger_at", time = position(5.0)));
        assert!(found[1].name(5.0).ends_with("7 · Lights"));
        assert!(found[3].name(5.0).ends_with(&t!("board.cue_deleted")));
    }

    #[test]
    fn what_is_wrong_with_a_trigger_is_told_of_the_draft() {
        let music = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let (id, target) = (music.id, wait());
        let start = Some(CueStart::Link(target.id));
        let show = Show { cues: vec![music, target], ..Show::default() };
        let mut sound = SoundCue::new("a.wav");
        sound.loop_mode = Repeat::Times(4);
        let told = |sound: &SoundCue, mark: &Mark| problems(&show, id, None, sound, Some(40.0), mark);
        let mut mark = Mark::trigger(5.0, start);
        assert!(told(&sound, &mark).is_empty());
        assert!(told(&sound, &Mark::trigger(5.0, None)).is_empty(), "the picker says it");
        mark.as_trigger_mut().unwrap().passes = Passes::only([2, 5]);
        let never = TimingIssue::TriggerPassNever { at: 5.0, pass: 5, passes: 4 };
        assert_eq!(told(&sound, &mark), [timing_text(&never)]);
        assert!(has_passes(&sound, 5.0, None));
        sound.loop_mode = Repeat::Off;
        assert!(told(&sound, &mark).is_empty(), "passes count in a loop only");
        assert!(!has_passes(&sound, 5.0, None));
        mark.at = 50.0;
        assert_eq!(told(&sound, &mark), [timing_text(&TimingIssue::TriggerOutside { at: 50.0 })]);
        let circle = Mark::trigger(5.0, Some(CueStart::Link(id)));
        assert_eq!(told(&sound, &circle), [problem_text(&Problem::Cue(CueProblem::TriggerCircle))]);
        let gone = Mark::trigger(5.0, Some(CueStart::Link(CueId::new())));
        let deleted = CueProblem::TriggerDeleted { place: MarkPlace { item: None, at: 5.0 } };
        assert_eq!(told(&sound, &gone), [problem_text(&Problem::Cue(deleted))]);
    }

    #[test]
    fn a_trigger_is_changed_by_its_id() {
        let mut marks = vec![Mark::trigger(2.0, None), Mark::jump(4.0), Mark::trigger(6.0, None)];
        let id = trigger(&marks[0]).id;
        put_at(&mut marks, id, 8.0004);
        assert_eq!(marks.iter().map(|mark| mark.at).collect::<Vec<_>>(), [4.0, 6.0, 8.0]);
        change(&mut marks, id, |own| own.passes = Passes::only([3]));
        assert_eq!(trigger(&marks[2]).passes, Passes::only([3]));
        remove(&mut marks, id);
        assert_eq!(marks.len(), 2);
        remove(&mut marks, id);
        assert_eq!(marks.len(), 2, "gone already");
    }
}
