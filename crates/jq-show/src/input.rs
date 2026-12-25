//! Live inputs: what comes in from outside while the show runs (a microphone, another program), and the cues that play
//! it ([`LiveCue`]).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::bus::{BusSend, default_sends};
use crate::curve::FadeCurves;
use crate::effect::Effect;
use crate::model::{Cue, CueKind, Show, omit_default_sends, omit_in_file};

/// Most inputs a show can have. The engine has as many (checked in `jq-core`, which knows both).
pub const MAX_INPUTS: usize = 32;

/// An input of the show. What it is on a machine (a device and its channels, a program) and its gain live in the
/// machine's settings, never in the show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub id: String,
    pub name: String,
}

impl Input {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into() }
    }
}

/// Plays an input of the show as it comes in, like a sound: with a level, fades and busses, but without a file, so
/// there is nothing to loop, to cut or to play at another rate. Pausing mutes it; it goes on with what comes in then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveCue {
    /// The input's id ([`Input::id`]); empty: none chosen yet. One the show does not have is kept: the cue runs in
    /// silence.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub input: String,
    /// Seconds until it ends; `None` = it runs until it is stopped.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: Option<f64>,
    /// Where it goes and how loud: never empty, no bus twice.
    #[serde(default = "default_sends", skip_serializing_if = "omit_default_sends")]
    pub busses: Vec<BusSend>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: f64,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_in: f64,
    /// Fade time used when this cue is faded without an explicit time, and for the end fade.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_out: f64,
    /// Fade out before the end; only a cue with a duration has one.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub end_fade: bool,
    /// Of the fade-in and the fade-out.
    #[serde(flatten)]
    pub curves: FadeCurves,
    /// What it goes through before its level, in this order; at most [`MAX_EFFECTS`](crate::MAX_EFFECTS).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub effects: Vec<Effect>,
}

impl LiveCue {
    /// Of the input `input` (its id), until it is stopped.
    pub fn new(input: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            duration: None,
            busses: default_sends(),
            volume_db: 0.0,
            pan: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            end_fade: false,
            curves: FadeCurves::default(),
            effects: Vec::new(),
        }
    }

    /// Seconds it lasts, if it ends by itself: never negative, and none for a duration that is no number.
    pub fn length(&self) -> Option<f64> {
        self.duration.filter(|secs| secs.is_finite()).map(|secs| secs.max(0.0))
    }

    /// Seconds of the fade before its end; 0 without one.
    pub fn end_fade_secs(&self) -> f64 {
        if self.end_fade && self.fade_out > 0.0 && self.length().is_some() { self.fade_out } else { 0.0 }
    }
}

impl Cue {
    /// Does `change` to it if it is a live cue, and to the live cues inside it.
    pub fn change_live(&mut self, change: &mut impl FnMut(&mut LiveCue)) {
        match &mut self.kind {
            CueKind::Live(live) => change(live),
            CueKind::Group(group) => group.cues.iter_mut().for_each(|cue| cue.change_live(change)),
            _ => {}
        }
    }
}

impl Show {
    /// The id of the show's one input, which a new live cue takes; none (empty) where there are none or several.
    pub fn only_input(&self) -> &str {
        if let [only] = &self.inputs[..] { &only.id } else { "" }
    }

    /// The input with this id.
    pub fn input(&self, id: &str) -> Option<&Input> {
        self.inputs.iter().find(|input| input.id == id)
    }

    /// The name of the input `id`; the id of one the show does not have.
    pub fn input_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.input(id).map_or(id, |input| &input.name)
    }

    /// The ids of the inputs that can be played: the show's, each once, up to [`MAX_INPUTS`]. Cues of those beyond are
    /// silent ([`crate::ValueIssue::InputBeyondLimit`]).
    pub fn playable_inputs(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        let ids = self.inputs.iter().map(|input| input.id.as_str()).filter(|id| seen.insert(*id));
        ids.take(MAX_INPUTS).collect()
    }

    /// The ids of the [playable inputs](Show::playable_inputs) a cue of the show uses, whether in the list, in a group
    /// or on the soundboard.
    pub fn used_inputs(&self) -> Vec<&str> {
        let used: HashSet<&str> = self
            .all()
            .into_iter()
            .filter_map(|cue| match &cue.kind {
                CueKind::Live(live) => Some(live.input.as_str()),
                _ => None,
            })
            .collect();
        self.playable_inputs().into_iter().filter(|id| used.contains(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GroupCue;

    fn live(input: &str) -> Cue {
        Cue::new(CueKind::Live(LiveCue::new(input)))
    }

    #[test]
    fn the_inputs_in_use_are_those_of_any_cue() {
        let mut show = Show {
            inputs: ["mic", "line", "unused", "mic"].map(|id| Input::new(id, id.to_uppercase())).to_vec(),
            ..Show::default()
        };
        assert!(show.used_inputs().is_empty());
        show.cues.push(live("gone"));
        let group = GroupCue { cues: vec![live("line")], ..GroupCue::default() };
        show.cues.push(Cue::new(CueKind::Group(group)));
        show.cues.push(live("mic"));
        assert_eq!(show.used_inputs(), ["mic", "line"]);
        assert_eq!((show.input_name("mic"), show.input_name("gone")), ("MIC", "gone"));
    }

    #[test]
    fn at_most_32_inputs_are_playable() {
        let inputs = (0..40).map(|i| Input::new(format!("in{i}"), "In")).collect();
        let show = Show { inputs, cues: vec![live("in31"), live("in32")], ..Show::default() };
        assert_eq!(show.playable_inputs().len(), MAX_INPUTS);
        assert_eq!(show.used_inputs(), ["in31"]);
    }

    #[test]
    fn only_a_duration_ends_it_with_a_fade() {
        let mut cue = LiveCue { end_fade: true, fade_out: 2.0, ..LiveCue::new("mic") };
        assert_eq!((cue.length(), cue.end_fade_secs()), (None, 0.0));
        cue.duration = Some(10.0);
        assert_eq!((cue.length(), cue.end_fade_secs()), (Some(10.0), 2.0));
        cue.end_fade = false;
        assert_eq!(cue.end_fade_secs(), 0.0);
        cue.duration = Some(-3.0);
        assert_eq!(cue.length(), Some(0.0));
    }

    #[test]
    fn a_live_cue_reads_back_as_written() {
        let written = |cue: &LiveCue| serde_json::to_value(CueKind::Live(cue.clone())).unwrap();
        let plain = LiveCue::new("mic");
        let short = serde_json::from_value(serde_json::json!({ "type": "live", "input": "mic" })).unwrap();
        assert_eq!(CueKind::Live(plain.clone()), short, "the rest has defaults");
        let full = LiveCue {
            duration: Some(30.0),
            busses: vec![BusSend { bus: "foyer".into(), level_db: -3.0 }],
            volume_db: -6.0,
            pan: 0.5,
            fade_in: 1.0,
            fade_out: 2.0,
            end_fade: true,
            curves: FadeCurves::both(crate::FadeCurve::DECIBEL),
            ..plain.clone()
        };
        for cue in [plain, full] {
            assert_eq!(serde_json::from_value::<CueKind>(written(&cue)).unwrap(), CueKind::Live(cue));
        }
    }
}
