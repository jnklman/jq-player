//! The inspector's tabs (which a cue type has, in a fixed order) and its notices (every problem of a cue, each pointing
//! to the tab and field it concerns); and the tab bar.
//!
//! The tab bar is gpui-base's `Tabs` (role tab list, one Tab stop on the selected tab, Left/Right/Home/End move the
//! focus between the tabs) drawn by us; the arrow keys also open the tab they move to (gpui-base's list only moves the
//! focus). The selected tab is scrolled into view.

use std::rc::Rc;

use gpui_kit::base::{Tab, Tabs};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, BoxShadow, ElementId, FontWeight, KeyDownEvent, Role, ScrollHandle, SharedString, TestSupportExt,
    Window, div, point, px, rgb,
};
use jq_backend::session::{CueProblem, Problem};
use jq_show::{Cue, CueKind, ValueIssue};

use crate::format::db;
use crate::i18n::t;
use crate::model::CueInfo;
use crate::problems::{problem_text, timing_text};
use crate::theme::{StyleExt, color, radius, space, text};
use crate::triggers::is_trigger_issue;

/// A tab of the inspector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InspectorTab {
    #[default]
    Main,
    Sound,
    Effects,
    Flow,
    Trigger,
    Notes,
}

impl InspectorTab {
    /// The element id's part.
    pub fn key(self) -> &'static str {
        match self {
            InspectorTab::Main => "main",
            InspectorTab::Sound => "sound",
            InspectorTab::Effects => "effects",
            InspectorTab::Flow => "flow",
            InspectorTab::Trigger => "trigger",
            InspectorTab::Notes => "notes",
        }
    }
}

/// A tab with its label.
#[derive(Clone, Debug, PartialEq)]
pub struct TabDef {
    pub id: InspectorTab,
    pub label: String,
}

/// Cues that sound: they have "Other cues on start".
pub fn plays_media(cue: &Cue) -> bool {
    cue.is_sounding()
}

/// Cues with a level, fades and busses of their own, the "Sound" tab.
pub fn has_audio(cue: &Cue) -> bool {
    matches!(cue.kind, CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_))
}

/// Types whose own fields can be edited for several cues at once.
fn multi_type(kind: &CueKind) -> bool {
    matches!(
        kind,
        CueKind::Volume(_)
            | CueKind::Pan(_)
            | CueKind::Rate(_)
            | CueKind::Reset(_)
            | CueKind::Pause(_)
            | CueKind::ExitLoop(_)
            | CueKind::Wait(_)
            | CueKind::Group(_)
            | CueKind::Timecode(_)
    )
}

/// The first tab's name for one cue's type (control cues: "Action").
fn type_main_label(cue: &Cue) -> Option<String> {
    Some(match cue.kind {
        CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_) => t!("inspector.tab.playback"),
        CueKind::Group(_) => t!("inspector.tab.group"),
        CueKind::Wait(_) => t!("inspector.tab.wait"),
        CueKind::Timecode(_) => t!("type.timecode"),
        CueKind::GoTo(_) => t!("inspector.tab.goto"),
        CueKind::Midi(_) | CueKind::Osc(_) => t!("inspector.tab.messages"),
        _ if cue.kind.control_kind().is_some() => t!("inspector.tab.action"),
        _ => return None,
    })
}

/// Name of the first tab, which holds what the cue type itself does; `None`: several cues share nothing there.
fn main_label(cues: &[Cue]) -> Option<String> {
    let first = cues.first()?;
    let type_name = first.kind.type_name();
    let same = cues.iter().all(|cue| cue.kind.type_name() == type_name);
    if cues.len() == 1 || (same && multi_type(&first.kind)) {
        return type_main_label(first);
    }
    cues.iter().all(plays_media).then(|| t!("inspector.tab.playback"))
}

/// The tabs for the edited cues, always in the same order. `top_level`: the (single) cue is not inside a group.
pub fn inspector_tabs(cues: &[Cue], top_level: bool) -> Vec<TabDef> {
    if cues.is_empty() {
        return Vec::new();
    }
    let tab = |id, label| TabDef { id, label };
    // A scene marker is only a heading: title, colour and script in the head, the detail text below.
    if cues.iter().any(|cue| cue.is_scene()) {
        return vec![tab(InspectorTab::Notes, t!("inspector.tab.notes"))];
    }
    let mut tabs = Vec::new();
    if let Some(main) = main_label(cues) {
        tabs.push(tab(InspectorTab::Main, main));
    }
    if cues.iter().all(has_audio) {
        tabs.push(tab(InspectorTab::Sound, t!("inspector.tab.sound")));
    }
    if cues.iter().all(|cue| cue.kind.can_have_effects()) {
        tabs.push(tab(InspectorTab::Effects, t!("inspector.tab.effects")));
    }
    tabs.push(tab(InspectorTab::Flow, t!("inspector.tab.flow")));
    // Hotkey and MIDI trigger: one top-level cue; the second trigger: cues that play for a while.
    if (cues.len() == 1 && top_level) || cues.iter().all(Cue::has_voice) {
        tabs.push(tab(InspectorTab::Trigger, t!("inspector.tab.trigger")));
    }
    tabs.push(tab(InspectorTab::Notes, t!("inspector.tab.notes")));
    tabs
}

/// The tab to show: the one chosen last (`remembered`) if the cues have it, else the first.
pub fn shown_tab(tabs: &[TabDef], remembered: InspectorTab) -> InspectorTab {
    if tabs.iter().any(|tab| tab.id == remembered) {
        remembered
    } else {
        tabs.first().map_or(InspectorTab::Main, |tab| tab.id)
    }
}

/// A problem of the cue in the notice box.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    /// Where it can be fixed; none for the backend's general problems.
    pub tab: Option<InspectorTab>,
    /// The row to reveal.
    pub field: Option<&'static str>,
}

/// Everything wrong with `cue`, for the notice box at the top of the inspector; `max_db` is the show's level ceiling.
pub fn notices_of(cue: &Cue, info: Option<&CueInfo>, max_db: f64) -> Vec<Notice> {
    let Some(info) = info else {
        return Vec::new();
    };
    let at = |text: String, tab: InspectorTab, field: &'static str| Notice {
        text,
        tab: Some(tab),
        field: Some(field),
    };
    let mut notices: Vec<Notice> = (info.problems.iter())
        .map(|problem| match problem {
            Problem::Value(ValueIssue::InputUnknown { .. } | ValueIssue::InputBeyondLimit { .. })
            | Problem::Cue(CueProblem::Input { .. }) => {
                at(problem_text(problem), InspectorTab::Main, "input")
            }
            Problem::Cue(CueProblem::TimecodeOutput { .. } | CueProblem::TimecodeOverlap { .. }) => {
                at(problem_text(problem), InspectorTab::Main, "timecode")
            }
            Problem::Cue(
                CueProblem::TriggerEmpty { .. }
                | CueProblem::TriggerDeleted { .. }
                | CueProblem::TriggerCircle,
            )
            | Problem::OwnCue { .. } => {
                // A playlist's are in the waveforms of its items.
                let list = matches!(cue.kind, CueKind::Playlist(_));
                at(problem_text(problem), InspectorTab::Main, if list { "files" } else { "triggers" })
            }
            _ => Notice { text: problem_text(problem), tab: None, field: None },
        })
        .collect();
    let file = if matches!(cue.kind, CueKind::Playlist(_)) { "files" } else { "file" };
    if info.missing {
        notices.push(at(t!("inspector.notice.missing"), InspectorTab::Main, file));
    }
    if let Some(name) = &info.case_mismatch {
        notices.push(at(t!("inspector.notice.case_mismatch", name = name), InspectorTab::Main, file));
    }
    for issue in &info.timing {
        let field = if is_trigger_issue(issue) { "triggers" } else { "range" };
        notices.push(at(timing_text(issue), InspectorTab::Main, field));
    }
    if info.normalize_stale {
        notices.push(at(t!("inspector.notice.normalize_stale"), InspectorTab::Sound, "normalize"));
    }
    if info.level_silenced {
        notices.push(at(t!("inspector.notice.level_silenced"), InspectorTab::Sound, "volume"));
    }
    if info.level_capped {
        let level = db(Some(max_db));
        notices.push(at(t!("inspector.notice.level_capped", level = level), InspectorTab::Sound, "volume"));
    }
    if info.target_missing {
        match cue.kind {
            CueKind::GoTo(_) => {
                notices.push(at(t!("inspector.notice.goto_target"), InspectorTab::Main, "target"))
            }
            CueKind::Stopwatch(_) => {
                notices.push(at(t!("inspector.notice.stopwatch_deleted"), InspectorTab::Main, "stopwatch"))
            }
            CueKind::ExitLoop(_) => {
                notices.push(at(t!("inspector.notice.exit_not_target"), InspectorTab::Flow, "next"))
            }
            _ => {}
        }
    }
    if info.repeat_blocked {
        notices.push(at(t!("inspector.notice.repeat_blocked"), InspectorTab::Flow, "repeat"));
    }
    notices
}

/// The tabs with a notice.
pub fn problem_tabs(notices: &[Notice]) -> Vec<InspectorTab> {
    let mut tabs: Vec<InspectorTab> = Vec::new();
    for tab in notices.iter().filter_map(|notice| notice.tab) {
        if !tabs.contains(&tab) {
            tabs.push(tab);
        }
    }
    tabs
}

/// The tab after (`step` 1) or before (−1) `active` in `tabs`, round (the arrow keys).
pub fn step_tab(tabs: &[TabDef], active: InspectorTab, step: isize) -> Option<InspectorTab> {
    let count = tabs.len() as isize;
    if count == 0 {
        return None;
    }
    let at = tabs.iter().position(|tab| tab.id == active).unwrap_or(0) as isize;
    Some(tabs[(at + step).rem_euclid(count) as usize].id)
}

/// Opens a tab.
type Select = Rc<dyn Fn(InspectorTab, &mut Window, &mut App)>;

/// The tab bar, scrolling sideways, a `line` under it: each tab 13 px text over a 2 px line, the selected one in `fg`
/// over `primary`, the others `muted_foreground` (`fg_2` while hovered); a 6 px dot in `stop_soft` (named "with
/// notice") on a tab with a notice; the keyboard's focus ring inside the tab. `scroll` keeps the bar's sideways
/// position; the selected tab is scrolled into view by the caller (`ScrollHandle::scroll_to_item`).
pub fn tab_bar(
    tabs: &[TabDef],
    active: InspectorTab,
    problems: &[InspectorTab],
    scroll: &ScrollHandle,
    select: impl Fn(InspectorTab, &mut Window, &mut App) + 'static,
    keyboard: bool,
) -> Tabs {
    let select: Select = Rc::new(select);
    let count = tabs.len();
    let items: Vec<_> = tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let selected = tab.id == active;
            let id = tab.id;
            let select = select.clone();
            let dot = problems.contains(&tab.id).then(|| {
                div()
                    .id(("tab-notice", i))
                    .role(Role::Image)
                    .aria_label(t!("inspector.tab_notice"))
                    .size(space(1.5))
                    .rounded(radius::FULL)
                    .bg(rgb(color::STOP_SOFT))
                    .test_support()
            });
            Tab::new(ElementId::Name(format!("inspector-tab-{}", tab.id.key()).into()))
                .selected(selected)
                .set_position(i + 1, count)
                .accessibility_label(SharedString::from(tab.label.clone()))
                .on_click(move |_, window, cx| select(id, window, cx))
                .flex_none()
                .gap(space(1.5))
                .mb(px(-1.0))
                .px(space(2.0))
                .py(space(1.5))
                .border_b_2()
                .border_color(if selected {
                    rgb(color::PRIMARY)
                } else {
                    gpui_kit::transparent_black().into()
                })
                .text(text::arbitrary(13.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::NORMAL)
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(rgb(if selected { color::FG } else { color::MUTED_FOREGROUND }))
                .when(!selected, |this| this.hover(|style| style.text_color(rgb(color::FG_2))))
                .when(keyboard, |this| {
                    // An inset shadow: a border would widen the tab, and the bar would clip an outer ring.
                    this.focus(|style| {
                        style.shadow(vec![BoxShadow {
                            color: rgb(color::RING).into(),
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: px(0.0),
                            spread_radius: px(2.0),
                            inset: true,
                        }])
                    })
                })
                .child(tab.label.clone())
                .children(dot)
        })
        .collect();
    let tabs: Vec<TabDef> = tabs.to_vec();
    Tabs::new("inspector-tabs")
        .key_context(crate::widgets::ROW)
        .aria_label(t!("inspector.tabs_label"))
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let step = match e.keystroke.key.as_str() {
                "right" => 1,
                "left" => -1,
                _ => return,
            };
            if let Some(next) = step_tab(&tabs, active, step) {
                select(next, window, cx);
            }
        })
        .flex()
        .flex_none()
        .gap(space(0.5))
        .border_b_1()
        .border_color(rgb(color::LINE))
        .px(space(2.5))
        .overflow_x_scroll()
        .track_scroll(scroll)
        .children(items)
}

#[cfg(test)]
mod tests {
    use jq_show::{GroupCue, SceneCue, WaitCue};

    use super::*;
    use jq_show::TimingIssue;

    fn cue(kind: CueKind) -> Cue {
        Cue::new(kind)
    }

    fn sound() -> Cue {
        cue(CueKind::Sound(serde_json::from_value(serde_json::json!({ "file": "a.wav" })).unwrap()))
    }

    fn ids(tabs: &[TabDef]) -> Vec<InspectorTab> {
        tabs.iter().map(|tab| tab.id).collect()
    }

    use InspectorTab::*;

    #[test]
    fn every_type_has_its_tabs_in_order() {
        assert_eq!(ids(&inspector_tabs(&[sound()], true)), [Main, Sound, Effects, Flow, Trigger, Notes]);
        let wait = cue(CueKind::Wait(WaitCue { duration: 1.0 }));
        assert_eq!(
            ids(&inspector_tabs(&[sound()], false)),
            [Main, Sound, Effects, Flow, Trigger, Notes],
            "second trigger"
        );
        assert_eq!(
            ids(&inspector_tabs(std::slice::from_ref(&wait), false)),
            [Main, Flow, Notes],
            "inside a group"
        );
        assert_eq!(ids(&inspector_tabs(&[cue(CueKind::Scene(SceneCue::default()))], true)), [Notes]);
        let group = cue(CueKind::Group(GroupCue::default()));
        assert_eq!(ids(&inspector_tabs(std::slice::from_ref(&group), true)), [Main, Flow, Trigger, Notes]);
        assert_eq!(inspector_tabs(std::slice::from_ref(&wait), true)[0].label, t!("inspector.tab.wait"));
        assert!(inspector_tabs(&[], true).is_empty());
        // Several: a sound and a playlist share playback and sound; a wait and a group only the flow.
        let playlist =
            cue(CueKind::Playlist(serde_json::from_value(serde_json::json!({ "items": [] })).unwrap()));
        assert_eq!(
            ids(&inspector_tabs(&[sound(), playlist], true)),
            [Main, Sound, Effects, Flow, Trigger, Notes]
        );
        assert_eq!(ids(&inspector_tabs(&[wait.clone(), group], true)), [Flow, Notes]);
        // A live cue has those of a sound cue, alone and with one.
        let live = cue(CueKind::Live(jq_show::LiveCue::new("mic")));
        let tabs = inspector_tabs(std::slice::from_ref(&live), true);
        assert_eq!(ids(&tabs), [Main, Sound, Effects, Flow, Trigger, Notes]);
        assert_eq!(tabs[0].label, t!("inspector.tab.playback"));
        assert_eq!(
            ids(&inspector_tabs(&[live, sound()], true)),
            [Main, Sound, Effects, Flow, Trigger, Notes]
        );
        // Two waits share their type's fields; no trigger tab for several cues without media.
        assert_eq!(ids(&inspector_tabs(&[wait.clone(), wait], true)), [Main, Flow, Notes]);
    }

    #[test]
    fn the_remembered_tab_is_shown_where_the_cues_have_it() {
        let tabs = inspector_tabs(&[sound()], true);
        assert_eq!(shown_tab(&tabs, Sound), Sound);
        let scene = inspector_tabs(&[cue(CueKind::Scene(SceneCue::default()))], true);
        assert_eq!(shown_tab(&scene, Sound), Notes);
        assert_eq!(shown_tab(&[], Sound), Main);
    }

    #[test]
    fn the_arrows_go_round() {
        let tabs = inspector_tabs(&[sound()], true);
        assert_eq!(step_tab(&tabs, Main, 1), Some(Sound));
        assert_eq!(step_tab(&tabs, Main, -1), Some(Notes));
        assert_eq!(step_tab(&tabs, Notes, 1), Some(Main));
        assert_eq!(step_tab(&[], Main, 1), None);
    }

    #[test]
    fn notices_point_to_their_tab_and_field() {
        let info = CueInfo {
            missing: true,
            timing: vec![TimingIssue::FadeInTooLong],
            level_capped: true,
            repeat_blocked: true,
            target_missing: true,
            ..CueInfo::default()
        };
        let notices = notices_of(&sound(), Some(&info), 6.0);
        let places: Vec<_> = notices.iter().map(|notice| (notice.tab, notice.field)).collect();
        assert_eq!(
            places,
            [
                (Some(Main), Some("file")),
                (Some(Main), Some("range")),
                (Some(Sound), Some("volume")),
                (Some(Flow), Some("repeat")),
            ]
        );
        assert!(notices[2].text.contains(&db(Some(6.0))));
        assert_eq!(problem_tabs(&notices), [Main, Sound, Flow]);
        assert!(notices_of(&sound(), None, 6.0).is_empty());
        // Of a trigger: at the list of them, of a playlist's at its items.
        let info = CueInfo { problems: vec![Problem::Cue(CueProblem::TriggerCircle)], ..CueInfo::default() };
        let list = cue(CueKind::Playlist(jq_show::PlaylistCue::new(vec!["a.wav".into()])));
        let field = |cue: &Cue| notices_of(cue, Some(&info), 6.0)[0].field;
        assert_eq!([field(&sound()), field(&list)], [Some("triggers"), Some("files")]);
        // What is wrong with an input is mended at its row.
        let live = cue(CueKind::Live(jq_show::LiveCue::new("mic")));
        let input = Problem::Value(ValueIssue::InputUnknown { input: "mic".into() });
        let why = jq_core::InputProblem::NotAssigned;
        let patch = Problem::Cue(CueProblem::Input { input: "Lectern".into(), why });
        let general = Problem::Value(ValueIssue::PanRange { item: None });
        let info = CueInfo { problems: vec![input, patch, general], ..CueInfo::default() };
        let places: Vec<_> =
            notices_of(&live, Some(&info), 6.0).iter().map(|notice| (notice.tab, notice.field)).collect();
        assert_eq!(places, [(Some(Main), Some("input")), (Some(Main), Some("input")), (None, None)]);
        // A missing target means something else per type.
        let info = CueInfo { target_missing: true, ..CueInfo::default() };
        let goto = notices_of(&cue(CueKind::GoTo(Default::default())), Some(&info), 6.0);
        assert!(goto.iter().any(|notice| notice.field == Some("target")));
    }
}
