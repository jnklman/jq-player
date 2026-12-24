//! Derived facts of a cue that several regions show, and how they are worded: what a cue and its type are called and
//! the type's colour, the chain arrows' labels, rate and transposition.

use jq_core::CueName;
use jq_show::{
    Cue, CueKind, FollowWhen, ItemOverrides, OthersAction, PlaylistItem, Repeat, SecondTrigger, Speed,
    StartStopAction,
};

use crate::format::number;
use crate::i18n::t;
use crate::model::{CueInfo, Pass};
use crate::theme::color;

/// How a cue is named in texts: its number, else its title in quotes.
pub fn cue_label(cue: &Cue) -> String {
    if !cue.number.is_empty() {
        return cue.number.clone();
    }
    quoted(&cue.title)
}

/// How a cue is named: "12 „Title“", the number alone, or the title in quotes.
pub fn cue_name(cue: &CueName) -> String {
    let CueName { number, title } = cue;
    if !number.is_empty() && !title.is_empty() {
        return t!("notice.cue_both", number = number, title = title);
    }
    if !number.is_empty() {
        return number.clone();
    }
    quoted(title)
}

/// A title in quotes, or that there is none.
fn quoted(title: &str) -> String {
    let title = if title.is_empty() { t!("cue.untitled") } else { title.to_owned() };
    t!("cue.quoted", title = title)
}

/// A cue as pickers name it: "number · title", without a number only the title.
pub fn picker_name(cue: &Cue) -> String {
    if cue.number.is_empty() { cue_label(cue) } else { format!("{} \u{b7} {}", cue.number, cue.title) }
}

/// The short type name of the list's type column.
pub fn type_label(cue: &Cue) -> String {
    match &cue.kind {
        CueKind::StartStop(start_stop) => match start_stop.action {
            StartStopAction::Start => t!("type.start"),
            StartStopAction::Stop => t!("type.stop"),
        },
        CueKind::Volume(_) => t!("type.fade"),
        CueKind::ExitLoop(_) => t!("type.exit_loop"),
        CueKind::Reset(_) => t!("type.reset"),
        CueKind::Stopwatch(_) => t!("type.stopwatch"),
        CueKind::Sound(_) => t!("type.sound"),
        CueKind::Live(_) => t!("type.live"),
        CueKind::Playlist(_) => t!("type.playlist"),
        CueKind::Wait(_) => t!("type.wait"),
        CueKind::Osc(_) => t!("type.osc"),
        CueKind::Midi(_) => t!("type.midi"),
        CueKind::Group(_) => t!("type.group"),
        CueKind::GoTo(_) => t!("type.goto"),
        CueKind::Scene(_) => t!("type.scene"),
        CueKind::Pause(_) => t!("type.pause"),
        CueKind::Pan(_) => t!("type.pan"),
        CueKind::Rate(_) => t!("type.rate"),
        CueKind::Position(_) => t!("type.position"),
    }
}

/// A cue type's full name, the inspector's type badge.
pub fn type_title(kind: &CueKind) -> String {
    match kind {
        CueKind::Sound(_) => t!("type_title.sound"),
        CueKind::Live(_) => t!("type_title.live"),
        CueKind::Playlist(_) => t!("type_title.playlist"),
        CueKind::Group(_) => t!("type_title.group"),
        CueKind::Wait(_) => t!("type_title.wait"),
        CueKind::Osc(_) => t!("type_title.osc"),
        CueKind::Midi(_) => t!("type_title.midi"),
        CueKind::GoTo(_) => t!("type_title.goto"),
        CueKind::Scene(_) => t!("type_title.scene"),
        CueKind::StartStop(_) => t!("type_title.start_stop"),
        CueKind::Pause(_) => t!("type_title.pause"),
        CueKind::Volume(_) => t!("type_title.volume"),
        CueKind::Pan(_) => t!("type_title.pan"),
        CueKind::Rate(_) => t!("type_title.rate"),
        CueKind::Position(_) => t!("type_title.position"),
        CueKind::ExitLoop(_) => t!("type_title.exit_loop"),
        CueKind::Reset(_) => t!("type_title.reset"),
        CueKind::Stopwatch(_) => t!("type_title.stopwatch"),
    }
}

/// The colour of a cue type's name, `0xrrggbb`.
pub fn type_color(kind: &CueKind) -> u32 {
    match kind {
        CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_) => color::PRIMARY,
        CueKind::Wait(_) | CueKind::GoTo(_) | CueKind::Stopwatch(_) => color::FG_2,
        CueKind::Osc(_) | CueKind::Midi(_) | CueKind::StartStop(_) => color::GO,
        CueKind::Group(_) | CueKind::Scene(_) => color::FG,
        CueKind::Pause(_) => color::PAUSE,
        CueKind::Volume(_) | CueKind::Pan(_) | CueKind::Rate(_) | CueKind::Reset(_) => color::FADE,
        CueKind::Position(_) => color::PROGRESS,
        CueKind::ExitLoop(_) => color::VAMP,
    }
}

/// How a cue's effect on the others is named.
pub fn others_label(effect: OthersAction) -> String {
    match effect {
        OthersAction::None => t!("others.none"),
        OthersAction::FadeOut => t!("others.fade_out"),
        OthersAction::Duck => t!("others.duck"),
    }
}

/// Whether a playlist item plays with any setting of its own; a gain or start of 0 is none.
pub fn has_overrides(item: &PlaylistItem) -> bool {
    item.overrides != ItemOverrides::default()
}

/// The playlist's items with `change` made to item `at`'s own settings; `None`: all of them back to the playlist's.
pub fn with_item(
    items: &[PlaylistItem],
    at: usize,
    change: Option<&dyn Fn(&mut ItemOverrides)>,
) -> Vec<PlaylistItem> {
    let mut items = items.to_vec();
    if let Some(item) = items.get_mut(at) {
        match change {
            Some(change) => change(&mut item.overrides),
            None => item.overrides = ItemOverrides::default(),
        }
    }
    items
}

/// The other cues linked with `cue`, in list order (`all` with groups' cues).
pub fn linked_cues<'a>(cue: &Cue, all: &[&'a Cue]) -> Vec<&'a Cue> {
    let Some(link) = cue.link else {
        return Vec::new();
    };
    all.iter().copied().filter(|other| other.link == Some(link) && other.id != cue.id).collect()
}

/// The second trigger's mode as the inspector names it.
pub fn second_trigger_label(trigger: &SecondTrigger) -> String {
    match trigger {
        SecondTrigger::Ignore => t!("second_trigger.ignore"),
        SecondTrigger::Pause => t!("second_trigger.pause"),
        SecondTrigger::Stop => t!("second_trigger.stop"),
        SecondTrigger::FadeOut => t!("second_trigger.fade_out"),
        SecondTrigger::Restart => t!("second_trigger.restart"),
        SecondTrigger::ExitLoop { .. } => t!("second_trigger.exit_loop"),
        SecondTrigger::NextItem => t!("second_trigger.next_item"),
    }
}

/// A vamp region as a fraction of the played range: `(left, width)`.
pub type Span = (f32, f32);

/// The vamp regions of a sound cue as fractions of its played range, for marking progress bars.
pub fn vamp_spans(cue: &Cue, info: Option<&CueInfo>) -> Vec<Span> {
    let CueKind::Sound(sound) = &cue.kind else {
        return Vec::new();
    };
    if sound.vamps.is_empty() {
        return Vec::new();
    }
    let Some(end) = sound.end.or_else(|| info.and_then(|info| info.cue_length)) else {
        return Vec::new();
    };
    if end <= sound.start {
        return Vec::new();
    }
    let range = end - sound.start;
    sound
        .vamps
        .iter()
        .map(|vamp| {
            let left = ((vamp.start - sound.start) / range).max(0.0);
            let right = ((vamp.end - sound.start) / range).min(1.0);
            (left as f32, (right - left).max(0.0) as f32)
        })
        .collect()
}

/// "Loop 2/3", "Loop 4/∞", "Vamp 1 · 3/∞".
pub fn pass_label(pass: &Pass) -> String {
    let count = pass.count.map_or_else(|| "∞".to_owned(), |count| count.to_string());
    let of = format!("{}/{count}", pass.pass);
    match pass.vamp {
        Some(vamp) => t!("status.vamp_pass", vamp = vamp, pass = of),
        None => t!("status.loop_pass", pass = of),
    }
}

/// "Vamp" for a sound cue with vamps, "Loop" for a loop over the whole range.
pub fn loop_label(cue: &Cue) -> String {
    match &cue.kind {
        CueKind::Sound(sound) if !sound.vamps.is_empty() => t!("status.vamp"),
        _ => t!("status.loop"),
    }
}

/// Whether a sound cue loops (vamps or a loop forever).
pub fn loops(cue: &Cue) -> bool {
    matches!(&cue.kind, CueKind::Sound(sound) if !sound.vamps.is_empty() || sound.loop_mode == Repeat::Forever)
}

/// The kind of a follow point, without its seconds or loop exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FollowKind {
    Start,
    After,
    AfterFadeIn,
    End,
    BeforeFadeOut,
    BeforeEnd,
    AfterEnd,
    LoopExit,
}

impl FollowKind {
    pub fn of(at: FollowWhen) -> Self {
        match at {
            FollowWhen::Start => Self::Start,
            FollowWhen::After { .. } => Self::After,
            FollowWhen::AfterFadeIn => Self::AfterFadeIn,
            FollowWhen::End => Self::End,
            FollowWhen::BeforeFadeOut => Self::BeforeFadeOut,
            FollowWhen::BeforeEnd { .. } => Self::BeforeEnd,
            FollowWhen::AfterEnd { .. } => Self::AfterEnd,
            FollowWhen::LoopExit { .. } => Self::LoopExit,
        }
    }

    /// How the inspector's list names it.
    pub fn label(self) -> String {
        match self {
            Self::Start => t!("follow.start"),
            Self::After => t!("follow.after"),
            Self::AfterFadeIn => t!("follow.after_fade_in"),
            Self::End => t!("follow.end"),
            Self::BeforeFadeOut => t!("follow.before_fade_out"),
            Self::BeforeEnd => t!("follow.before_end"),
            Self::AfterEnd => t!("follow.after_end"),
            Self::LoopExit => t!("follow.loop_exit"),
        }
    }
}

/// The points a cue type offers, in the order of the inspector's list.
pub fn follow_points(cue: &Cue) -> Vec<FollowKind> {
    use FollowKind::*;
    match &cue.kind {
        CueKind::Sound(_) => vec![Start, After, AfterFadeIn, BeforeFadeOut, BeforeEnd, End, AfterEnd],
        CueKind::Live(live) if live.length().is_some() => {
            vec![Start, After, AfterFadeIn, BeforeFadeOut, BeforeEnd, End, AfterEnd]
        }
        // Without a duration its end is not known before.
        CueKind::Live(_) => vec![Start, After, AfterFadeIn, End, AfterEnd],
        CueKind::Playlist(_) => vec![Start, After, AfterFadeIn, BeforeEnd, End, AfterEnd],
        CueKind::Group(_) => vec![Start, After, End, AfterEnd],
        CueKind::Wait(_) | CueKind::Volume(_) | CueKind::Pan(_) | CueKind::Rate(_) | CueKind::Reset(_) => {
            vec![Start, After, BeforeEnd, End, AfterEnd]
        }
        CueKind::ExitLoop(_) => vec![Start, After, LoopExit],
        _ => vec![Start, After],
    }
}

/// The point the inspector shows as chosen: the stored one, or how the cue's type reads it where it does not offer
/// that (a new cue's "end", for one that is over as soon as it fires).
pub fn shown_point(cue: &Cue) -> FollowWhen {
    let at = cue.follow.when;
    if follow_points(cue).contains(&FollowKind::of(at)) { at } else { cue.effective_follow() }
}

/// A point of `kind`, keeping the seconds of `from` where both have some.
pub fn follow_when(kind: FollowKind, from: FollowWhen) -> FollowWhen {
    let secs = match from {
        FollowWhen::After { secs } | FollowWhen::BeforeEnd { secs } | FollowWhen::AfterEnd { secs } => {
            Some(secs)
        }
        _ => None,
    };
    match kind {
        FollowKind::Start => FollowWhen::Start,
        FollowKind::After => FollowWhen::After { secs: secs.unwrap_or(5.0) },
        FollowKind::AfterFadeIn => FollowWhen::AfterFadeIn,
        FollowKind::End => FollowWhen::End,
        FollowKind::BeforeFadeOut => FollowWhen::BeforeFadeOut,
        FollowKind::BeforeEnd => FollowWhen::BeforeEnd { secs: secs.unwrap_or(2.0) },
        FollowKind::AfterEnd => FollowWhen::AfterEnd { secs: secs.unwrap_or(2.0) },
        FollowKind::LoopExit => FollowWhen::LoopExit { of: None },
    }
}

/// Sound cues inside a loop exit target (the target itself if it is one) whose loop it can leave.
pub fn loop_cues(target: Option<&Cue>) -> Vec<&Cue> {
    let Some(target) = target else {
        return Vec::new();
    };
    match &target.kind {
        CueKind::Group(group) => group.cues.iter().flat_map(|cue| loop_cues(Some(cue))).collect(),
        CueKind::Sound(sound) if !sound.vamps.is_empty() || sound.loop_mode == Repeat::Forever => {
            vec![target]
        }
        _ => Vec::new(),
    }
}

/// Seconds rounded to tenths, as many decimals as needed: "5 s", "2,5 s".
fn short_secs(value: f64) -> String {
    format!("{} s", number((value * 10.0).round() / 10.0, None))
}

/// The short label on a chain arrow: "Start", "+5 s", "Fade-in", "End", "Fade-out", "Vamp", and on two lines, as
/// it would reach over the playhead mark on one, "End" over "−2 s" or "+2 s".
pub fn follow_badge(at: FollowWhen) -> String {
    match at {
        FollowWhen::Start => t!("follow.badge_start"),
        FollowWhen::After { secs } => format!("+{}", short_secs(secs)),
        FollowWhen::AfterFadeIn => t!("follow.badge_fade_in"),
        FollowWhen::End => t!("follow.badge_end"),
        FollowWhen::BeforeFadeOut => t!("follow.badge_fade_out"),
        FollowWhen::BeforeEnd { secs } => {
            format!("{}\n\u{2212}{}", t!("follow.badge_end"), short_secs(secs))
        }
        FollowWhen::AfterEnd { secs } => format!("{}\n+{}", t!("follow.badge_end"), short_secs(secs)),
        FollowWhen::LoopExit { .. } => t!("follow.badge_vamp"),
    }
}

/// "80 %", "102,5 %".
pub fn rate_label(rate: f64) -> String {
    format!("{} %", number((rate * 10.0).round() / 10.0, None))
}

/// A step of the rate: "+5 %", "−2,5 %", "±0 %".
pub fn rate_step_label(points: f64) -> String {
    let rounded = (points * 10.0).round() / 10.0;
    let sign = match rounded {
        0.0 => "±",
        up if up > 0.0 => "+",
        _ => "\u{2212}",
    };
    format!("{sign}{}", rate_label(rounded.abs()))
}

/// "+3 st", "−1,5 st", "±0 st".
pub fn transpose_label(semitones: f64) -> String {
    let rounded = (semitones * 100.0).round() / 100.0;
    let unit = t!("speed.semitones");
    if rounded == 0.0 {
        return format!("±0 {unit}");
    }
    let sign = if rounded > 0.0 { "+" } else { "\u{2212}" };
    format!("{sign}{} {unit}", number(rounded.abs(), None))
}

/// "80 %", "+3 st", "80 % · +3 st"; empty at the original speed and pitch.
pub fn speed_summary(speed: &Speed) -> String {
    let mut parts = Vec::new();
    if speed.rate != 100.0 {
        parts.push(rate_label(speed.rate));
    }
    if speed.transpose != 0.0 {
        parts.push(transpose_label(speed.transpose));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use jq_show::{Follow, SoundCue, Vamp, WaitCue};

    use super::*;

    fn sound() -> Cue {
        Cue::new(CueKind::Sound(SoundCue::new("a.wav")))
    }

    /// Before its end only if that is known.
    #[test]
    fn a_live_cue_offers_the_points_it_has() {
        let live =
            |duration| Cue::new(CueKind::Live(jq_show::LiveCue { duration, ..jq_show::LiveCue::new("mic") }));
        let before = [FollowKind::BeforeEnd, FollowKind::BeforeFadeOut];
        let has = |cue: &Cue| before.map(|kind| follow_points(cue).contains(&kind));
        assert_eq!((has(&live(Some(5.0))), has(&live(None))), ([true; 2], [false; 2]));
        let mut open = live(None);
        open.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.0 });
        assert_eq!(shown_point(&open), FollowWhen::End);
        assert_eq!(type_label(&open), t!("type.live"));
    }

    #[test]
    fn chain_labels_follow_the_type() {
        let mut wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        wait.follow = Follow::new(FollowWhen::After { secs: 2.54 });
        assert_eq!(follow_badge(wait.effective_follow()).replace(',', "."), "+2.5 s");
        wait.follow = Follow::new(FollowWhen::AfterFadeIn);
        assert_eq!(wait.effective_follow(), FollowWhen::Start, "no fade-in");
        wait.follow = Follow::new(FollowWhen::BeforeFadeOut);
        assert_eq!(wait.effective_follow(), FollowWhen::End);
        let mut music = sound();
        music.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.0 });
        assert_eq!(
            follow_badge(music.effective_follow()),
            format!("{}\n\u{2212}2 s", t!("follow.badge_end"))
        );
        // The points at the fades, with the fades there and without.
        let badge = |at: FollowWhen, fade_in: f64, end_fade: bool| {
            let mut faded = SoundCue::new("a.wav");
            (faded.fade_in, faded.fade_out, faded.end_fade) = (fade_in, 3.0, end_fade);
            let mut cue = Cue::new(CueKind::Sound(faded));
            cue.follow = Follow::new(at);
            follow_badge(cue.effective_follow())
        };
        assert_eq!(badge(FollowWhen::AfterFadeIn, 2.0, false), t!("follow.badge_fade_in"));
        assert_eq!(badge(FollowWhen::AfterFadeIn, 0.0, false), t!("follow.badge_start"));
        assert_eq!(badge(FollowWhen::BeforeFadeOut, 0.0, true), t!("follow.badge_fade_out"));
        assert_eq!(badge(FollowWhen::BeforeFadeOut, 0.0, false), t!("follow.badge_end"));
        let after = FollowWhen::AfterEnd { secs: 2.0 };
        music.follow = Follow::new(after);
        assert!(follow_badge(music.effective_follow()).ends_with("\n+2 s"));
        let mut midi = Cue::new(CueKind::Midi(jq_show::MidiCue { messages: Vec::new() }));
        midi.follow = Follow::new(after);
        assert_eq!(midi.effective_follow(), FollowWhen::After { secs: 2.0 }, "over as it starts");
    }

    /// Whatever is stored, the inspector's list has an entry for it.
    #[test]
    fn every_type_shows_a_point_it_offers() {
        use jq_show::ControlKind;
        let points = [
            FollowWhen::default(),
            FollowWhen::AfterFadeIn,
            FollowWhen::BeforeFadeOut,
            FollowWhen::BeforeEnd { secs: 2.0 },
            FollowWhen::AfterEnd { secs: 2.0 },
            FollowWhen::LoopExit { of: None },
        ];
        let mut cues = vec![
            sound(),
            Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })),
            Cue::new(CueKind::Midi(jq_show::MidiCue { messages: Vec::new() })),
        ];
        let controls = [ControlKind::Rate, ControlKind::ExitLoop, ControlKind::Pause];
        cues.extend(
            controls.map(|kind| Cue::new(CueKind::control(kind, jq_show::Targets::Cues(Vec::new())))),
        );
        for cue in &mut cues {
            for at in points {
                cue.follow = Follow::new(at);
                let shown = FollowKind::of(shown_point(cue));
                assert!(follow_points(cue).contains(&shown), "{}: {at:?}", cue.kind.type_name());
            }
        }
        let rate = &mut cues[3];
        rate.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.0 });
        assert_eq!(rate.effective_follow(), rate.follow.when, "it takes its time, as a volume cue");
    }

    #[test]
    fn vamps_and_loops() {
        let mut music = sound();
        assert!(!loops(&music));
        if let CueKind::Sound(sound) = &mut music.kind {
            sound.start = 10.0;
            sound.end = Some(20.0);
            sound.vamps = vec![Vamp { start: 12.0, end: 15.0 }];
        }
        assert!(loops(&music));
        assert_eq!(loop_label(&music), t!("status.vamp"));
        assert_eq!(vamp_spans(&music, None), vec![(0.2, 0.3)]);
        let pass = Pass { pass: 2, count: None, vamp: None };
        assert!(pass_label(&pass).contains("2/∞"));
    }

    #[test]
    fn follow_points_keep_their_seconds() {
        assert_eq!(follow_points(&sound()).len(), 7);
        assert_eq!(
            follow_when(FollowKind::After, FollowWhen::BeforeEnd { secs: 3.0 }),
            FollowWhen::After { secs: 3.0 }
        );
        assert_eq!(follow_when(FollowKind::BeforeEnd, FollowWhen::End), FollowWhen::BeforeEnd { secs: 2.0 });
        assert_eq!(follow_when(FollowKind::After, FollowWhen::Start), FollowWhen::After { secs: 5.0 });
        assert_eq!(follow_when(FollowKind::LoopExit, FollowWhen::Start), FollowWhen::LoopExit { of: None });
        assert_eq!(FollowKind::of(FollowWhen::BeforeEnd { secs: 1.0 }), FollowKind::BeforeEnd);
        let mut music = sound();
        assert!(loop_cues(Some(&music)).is_empty());
        if let CueKind::Sound(sound) = &mut music.kind {
            sound.loop_mode = Repeat::Forever;
        }
        assert_eq!(loop_cues(Some(&music)).len(), 1);
    }

    #[test]
    fn an_item_has_settings_of_its_own_or_not() {
        let items = vec![PlaylistItem::new("a.wav"), PlaylistItem::new("b.wav")];
        assert!(!has_overrides(&items[0]));
        let mut zero = items[0].clone();
        zero.overrides.gain_db = 0.0;
        assert!(!has_overrides(&zero), "a gain of 0 is the playlist's");
        let changed = with_item(&items, 1, Some(&|own: &mut ItemOverrides| own.rate = Some(90.0)));
        assert!(!has_overrides(&changed[0]) && has_overrides(&changed[1]));
        assert_eq!(changed[1].file, "b.wav");
        let reset = with_item(&changed, 1, None);
        assert_eq!(reset, items);
        assert_eq!(with_item(&items, 5, None), items, "no such item");
    }

    #[test]
    fn speed_and_labels() {
        assert_eq!(speed_summary(&Speed::default()), "");
        let speed = Speed { rate: 80.0, transpose: -1.5, ..Speed::default() };
        assert_eq!(
            speed_summary(&speed).replace(',', "."),
            format!("80 % · \u{2212}1.5 {}", t!("speed.semitones"))
        );
        let mut untitled = sound();
        assert!(cue_label(&untitled).contains(&t!("cue.untitled")));
        untitled.number = "7".into();
        assert_eq!(cue_label(&untitled), "7");
        assert!(!untitled.is_placeholder());
        assert!(Cue::new(CueKind::Sound(SoundCue::placeholder())).is_placeholder());
    }

    #[test]
    fn cues_are_named_like_notices() {
        let both = CueName { number: "3".into(), title: "Rain".into() };
        assert!(cue_name(&both).contains("Rain") && cue_name(&both).contains('3'));
        assert_eq!(cue_name(&CueName { number: "3".into(), title: String::new() }), "3");
        assert!(cue_name(&CueName::default()).contains(&t!("cue.untitled")));
    }
}
