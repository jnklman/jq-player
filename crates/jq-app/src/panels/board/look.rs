//! How a soundboard button is drawn: what it says ([`ButtonLook`]) worked out apart from drawing it, so it can be tested
//! without a window, its colours ([`Face`]) and its sizes ([`Scale`]).

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, FontWeight, Hsla, Pixels, Stateful, div, hsla, px, rgb};
use jq_show::{BoardAction, BoardButton, ButtonAction, ButtonContent, CueId};

use crate::assets::Icon;
use crate::board::action_name;
use crate::cue::{EffectsMark, effects_mark, type_title};
use crate::format;
use crate::i18n::t;
use crate::keys::key_text;
use crate::model::{Progress, RunState, ShowModel};
use crate::panels::cues::status::{cue_status, cue_warnings, is_queued, is_running, running_endless};
use crate::theme::{StyleExt, alpha, color, radius, text};
use crate::widgets::{icon, parse_hex, progress_fill};

/// The least size a cell gets; below it the grid scrolls.
pub const LEAST: (f32, f32) = (92.0, 64.0);

/// What a button is doing, for its face and its accessible name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doing {
    #[default]
    Nothing,
    Runs,
    Paused,
    FadesOut,
    /// In its pre-wait.
    Waits,
}

impl Doing {
    /// It sounds: its face is lit.
    fn sounds(self) -> bool {
        matches!(self, Doing::Runs | Doing::FadesOut)
    }
}

/// What a button shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ButtonLook {
    /// The cue it starts, if it does.
    pub cue: Option<CueId>,
    pub title: String,
    pub color: Option<String>,
    /// What tells it from one with a cue of its own.
    pub mark: Option<Icon>,
    /// Its cue has effects.
    pub effects: Option<EffectsMark>,
    pub hotkey: Option<String>,
    /// The line under the title: the time left while it plays, else what it is set to.
    pub status: String,
    /// What else there is to say, for accessibility clients.
    pub info: Option<String>,
    pub doing: Doing,
    pub progress: Option<Progress>,
    /// It cannot play as set, or what it is for was deleted.
    pub bad: bool,
    pub warnings: Vec<String>,
    /// Its cue is disarmed: a press does nothing.
    pub disarmed: bool,
    /// Sounds only while it is held.
    pub releases: bool,
}

impl ButtonLook {
    pub fn of(button: &BoardButton, show: &ShowModel, state: &RunState) -> Self {
        let hotkey = button.hotkey().map(key_text);
        let (mark, id, label, own_color) = match &button.content {
            ButtonContent::Cue(cue) => (None, cue.id, None, None),
            ButtonContent::Link(link) => {
                (Some(Icon::LinkSimple), link.cue, link.label.clone(), link.color.clone())
            }
            ButtonContent::Action(action) => return Self { hotkey, ..Self::of_action(action, show, state) },
        };
        let Some(cue) = show.cue(id) else {
            return Self {
                title: label.unwrap_or_default(),
                mark,
                hotkey,
                status: t!("board.cue_deleted"),
                bad: true,
                ..Self::default()
            };
        };
        let live = is_running(cue, state);
        let status = cue_status(show, state, cue, live);
        let active = state.active(cue.id);
        let doing = if status.paused {
            Doing::Paused
        } else if status.fading_out {
            Doing::FadesOut
        } else if is_queued(cue, state) {
            Doing::Waits
        } else if live {
            Doing::Runs
        } else {
            Doing::Nothing
        };
        let text = match active {
            // Without a signal that comes first: a button has room for one thing.
            Some(_) if status.dry => t!("status.no_signal"),
            Some(active) => running_endless(active).unwrap_or_else(|| {
                format!("\u{2212}{}", format::running(active.elapsed, active.remaining).1)
            }),
            // Of these two, what became of the last press.
            None => status.info.clone().filter(|_| status.held.is_some()).unwrap_or(status.text),
        };
        // A press does nothing then, unless it still runs.
        let disarmed = cue.disarmed && !live;
        let text = if disarmed { t!("cuerow.disarmed") } else { text };
        let title = label.filter(|label| !label.is_empty()).unwrap_or_else(|| cue.title.clone());
        Self {
            cue: Some(cue.id),
            title: if title.is_empty() { type_title(&cue.kind) } else { title },
            color: own_color.or_else(|| cue.color.clone()),
            mark,
            effects: effects_mark(cue),
            hotkey,
            status: text,
            info: status.info,
            doing,
            progress: status.progress.filter(|_| live || status.copying),
            bad: status.bad || status.dry,
            warnings: cue_warnings(show, cue),
            disarmed,
            releases: cue.release_trigger,
        }
    }

    /// A button without a cue: its action's name under a label of its own, else as its title.
    fn of_action(own: &ButtonAction, show: &ShowModel, state: &RunState) -> Self {
        let name = match own.action {
            // What the press would do now.
            BoardAction::TogglePauseAll if state.resumes() => t!("action.resume_all"),
            action => action_name(action, show),
        };
        let page = match own.action {
            BoardAction::OpenPage(id) => show.view.show.page(id),
            _ => None,
        };
        let loaded = own.action.loaded_cue().and_then(|cue| crate::board::loadable(show, cue));
        let bad = match own.action {
            BoardAction::OpenPage(_) => page.is_none(),
            BoardAction::LoadAt { .. } => loaded.is_none(),
            _ => false,
        };
        let label = own.label.clone().filter(|label| !label.is_empty());
        let (title, status) = match label {
            Some(label) => (label, name),
            None => (name, String::new()),
        };
        let inherited =
            page.and_then(|page| page.color.clone()).or_else(|| loaded.and_then(|cue| cue.color.clone()));
        Self {
            title,
            color: own.color.clone().or(inherited),
            mark: Some(Icon::CursorClick),
            status,
            bad,
            ..Self::default()
        }
    }

    /// The accessible name: title, status and key.
    pub fn label(&self) -> String {
        let mut parts = vec![self.title.clone(), self.status.clone()];
        parts.extend(self.info.clone().filter(|info| self.doing != Doing::Nothing && *info != self.status));
        parts.extend(self.hotkey.clone());
        parts.retain(|part| !part.is_empty());
        parts.join(", ")
    }
}

/// A button's colours: in the hue of its cue, dark enough for white text, or neutral; lighter while it sounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub fill: Hsla,
    pub hover: Hsla,
    /// Where it has played.
    pub played: Hsla,
    /// The ledge it stands on.
    pub ledge: Hsla,
}

impl Face {
    pub fn of(look: &ButtonLook) -> Self {
        let lit = look.doing.sounds();
        if look.bad {
            return Self {
                fill: rgb(0x2a1416).into(),
                hover: rgb(0x33181b).into(),
                played: rgb(color::STOP_LINE).into(),
                ledge: rgb(0x1a0c0d).into(),
            };
        }
        let Some(tint) = look.color.as_deref().and_then(parse_hex) else {
            return Self {
                fill: rgb(if lit { color::LINE_STRONG } else { color::HOVER }).into(),
                hover: rgb(if lit { 0x353b44 } else { color::LINE }).into(),
                played: rgb(if lit { 0x4b5768 } else { 0x394250 }).into(),
                ledge: rgb(0x0a0c0e).into(),
            };
        };
        // A grey stays one.
        let shade = |lightness: f32| hsla(tint.h, tint.s.min(0.5), lightness, 1.0);
        let (fill, hover, played) = if lit { (0.29, 0.31, 0.42) } else { (0.24, 0.27, 0.37) };
        Self { fill: shade(fill), hover: shade(hover), played: shade(played), ledge: shade(0.13) }
    }
}

/// The text sizes and paddings of a page's buttons, by the size of its cells: larger where there is room, as on a
/// second screen to be read from a distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub title: text::Size,
    pub small: text::Size,
    pub pad: Pixels,
}

impl Scale {
    pub fn of(width: f32, height: f32) -> Self {
        let size = |size: f32, line: f32| text::Size { size: px(size), line: px(line) };
        if width >= 190.0 && height >= 130.0 {
            Self { title: size(20.0, 25.0), small: size(15.0, 19.0), pad: px(14.0) }
        } else if width >= 130.0 && height >= 92.0 {
            Self { title: size(15.0, 19.0), small: size(12.0, 16.0), pad: px(10.0) }
        } else {
            Self { title: size(13.0, 16.0), small: size(11.0, 14.0), pad: px(7.0) }
        }
    }
}

/// The content of a button: the part played behind the title (two lines at most) and the bottom line with the status
/// and the key. `play`: room at the bottom right for the selected button's play button. `grip`: room at the top right for
/// its [`grip`].
pub fn content(look: &ButtonLook, face: &Face, scale: Scale, play: bool, grip: bool) -> Vec<AnyElement> {
    let mark = |glyph: Icon, colour: Hsla| {
        div().flex().flex_none().text_color(colour).child(icon(glyph, scale.small.line - px(2.0)))
    };
    let soft = alpha(color::FG, 0.8);
    let played = look.progress.map(|progress| {
        progress_fill(progress, face.played, radius::LG).absolute().inset_0().into_any_element()
    });
    let title = div()
        .relative()
        .w_full()
        .text(scale.title)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if look.disarmed { color::DIM } else { color::FG }))
        .when(look.disarmed, |this| this.line_through())
        .line_clamp(2)
        .text_ellipsis()
        .when(grip, |this| this.pr(scale.title.line))
        .child(look.title.clone());
    let status = div()
        .flex()
        .min_w_0()
        .flex_1()
        .items_center()
        .gap(px(4.0))
        .children(look.mark.map(|glyph| mark(glyph, soft)))
        .children(
            (!look.warnings.is_empty() || look.bad)
                .then(|| mark(Icon::WarningFill, rgb(color::STOP_SOFT).into())),
        )
        // The time left needs the room while it plays.
        .children(look.effects.as_ref().filter(|_| look.doing == Doing::Nothing).map(|effects| {
            let off = |this: Div| this.text_color(alpha(color::FG, 0.5)).line_through();
            div().flex_none().when(!effects.on, off).child(t!("mixer.fx"))
        }))
        .child(div().min_w_0().truncate().child(look.status.clone()));
    let key = look.hotkey.clone().filter(|_| !play).map(|key| {
        div()
            .flex_none()
            .max_w(gpui_kit::relative(0.5))
            .truncate()
            .rounded(radius::SM)
            .bg(alpha(0x000000, 0.4))
            .px(px(4.0))
            .child(key)
    });
    let bottom = div()
        .relative()
        .flex()
        .w_full()
        .items_center()
        .gap(px(4.0))
        .mono()
        .text(scale.small)
        .text_color(if look.bad { rgb(color::STOP_SOFT).into() } else { soft })
        .when(play, |this| this.pr(scale.small.line + px(8.0)))
        .child(status)
        .children(key);
    played.into_iter().chain([title.into_any_element(), bottom.into_any_element()]).collect()
}

/// The side of the [`grip`]'s square.
pub fn grip_size(scale: Scale) -> Pixels {
    scale.title.line + scale.pad + scale.pad
}

/// The grip at a button's top right in edit mode, by which the mouse and a finger drag it; elsewhere on the button a
/// finger scrolls the grid. It reaches up to the corner, so it is found easily.
pub fn grip(scale: Scale) -> Stateful<Div> {
    div()
        .id("board-grip")
        .absolute()
        .top_0()
        .right_0()
        .flex()
        .items_center()
        .justify_center()
        .size(grip_size(scale))
        .cursor_grab()
        .touch_drag()
        .text_color(alpha(color::FG, 0.45))
        .hover(|style| style.text_color(alpha(color::FG, 0.8)))
        .child(icon(Icon::DotsSixVertical, scale.title.line))
}

#[cfg(test)]
mod tests {
    use jq_show::{Cell, Chord};

    use super::*;
    use crate::board::tests::{board, model};
    use crate::model::Active;

    #[test]
    fn a_button_shows_its_cue_or_that_it_is_gone() {
        let mut show = board();
        show.soundboard[0].buttons[0] = {
            let mut cue = show.soundboard[0].buttons[0].own_cue().unwrap().clone();
            cue.hotkey = Some(Chord::new("F5", ""));
            BoardButton::own(Cell::new(0, 0), cue)
        };
        let state = RunState::default();
        let shown = model(show.clone());
        let looks: Vec<_> =
            shown.pages()[0].buttons.iter().map(|button| ButtonLook::of(button, &shown, &state)).collect();
        assert_eq!((looks[0].title.as_str(), looks[0].mark, looks[0].doing), ("Boom", None, Doing::Nothing));
        assert_eq!(looks[0].hotkey.as_deref(), Some("F5"));
        let listed = (looks[1].title.as_str(), looks[1].mark, looks[1].bad);
        assert_eq!(listed, ("Rain", Some(Icon::LinkSimple), false));

        let ButtonContent::Link(link) = &mut show.soundboard[0].buttons[1].content else { unreachable!() };
        link.label = Some("Weather".into());
        link.color = Some("#ff0000".into());
        let shown = model(show.clone());
        let look = ButtonLook::of(&shown.pages()[0].buttons[1], &shown, &state);
        assert_eq!((look.title.as_str(), look.color.as_deref()), ("Weather", Some("#ff0000")), "its own");

        show.cues.clear();
        let shown = model(show);
        let look = ButtonLook::of(&shown.pages()[0].buttons[1], &shown, &state);
        assert!(look.bad);
        assert_eq!(look.status, t!("board.cue_deleted"));
    }

    #[test]
    fn an_action_button_says_what_it_does() {
        let mut show = board();
        let page = show.soundboard[1].id;
        show.soundboard[1].color = Some("#336699".into());
        let state = RunState::default();
        let look = |show: &jq_show::Show, own: ButtonAction| {
            let button =
                BoardButton { content: ButtonContent::Action(own), ..show.soundboard[0].buttons[0].clone() };
            ButtonLook::of(&button, &model(show.clone()), &state)
        };
        let fade = ButtonAction::new(BoardAction::FadeAll);
        let plain = look(&show, fade.clone());
        assert_eq!(plain.title, t!("action.fade_all"));
        let named = look(&show, ButtonAction { label: Some("Out".into()), ..fade });
        assert_eq!((named.title.as_str(), named.status), ("Out", t!("action.fade_all")));

        let open = ButtonAction::new(BoardAction::OpenPage(page));
        let opens = look(&show, open.clone());
        assert_eq!(
            (opens.title, opens.color),
            (t!("board.open_named", page = "Beds"), Some("#336699".into()))
        );
        show.soundboard.pop();
        let gone = look(&show, open);
        assert_eq!((gone.bad, gone.title), (true, t!("board.page_deleted")));
    }

    #[test]
    fn a_load_button_names_its_cue_and_time() {
        let mut show = board();
        show.cues[0].color = Some("#228844".into());
        let rain = show.cues[0].id;
        let state = RunState::default();
        let look = |show: &jq_show::Show, start| {
            let own = ButtonAction::new(BoardAction::load_at(rain, 90.0, start));
            let button =
                BoardButton { content: ButtonContent::Action(own), ..show.soundboard[0].buttons[0].clone() };
            ButtonLook::of(&button, &model(show.clone()), &state)
        };
        let loads = look(&show, false);
        assert_eq!(loads.title, t!("board.load_at", cue = "1", time = "1:30"));
        assert_eq!(loads.color.as_deref(), Some("#228844"));
        let starts = look(&show, true);
        assert_eq!(starts.title, t!("board.start_at", cue = "1", time = "1:30"));
        show.cues.clear();
        let gone = look(&show, false);
        assert_eq!((gone.bad, gone.title), (true, t!("board.cue_deleted")));
    }

    #[test]
    fn a_button_marks_the_effects_of_its_cue() {
        use jq_show::{Effect, EffectKind, EffectType};
        let mut show = board();
        let ButtonContent::Cue(cue) = &mut show.soundboard[0].buttons[0].content else { panic!("a cue") };
        let mut reverb = Effect::new(EffectKind::new(EffectType::Reverb, false));
        *cue.kind.effects_mut().unwrap() = vec![reverb.clone()].into();
        let look = |show: &jq_show::Show| {
            ButtonLook::of(&show.soundboard[0].buttons[0], &model(show.clone()), &RunState::default())
        };
        assert!(look(&show).effects.is_some_and(|mark| mark.on));
        reverb.off = true;
        let ButtonContent::Cue(cue) = &mut show.soundboard[0].buttons[0].content else { panic!("a cue") };
        *cue.kind.effects_mut().unwrap() = vec![reverb].into();
        assert!(look(&show).effects.is_some_and(|mark| !mark.on));
        assert_eq!(look(&board()).effects, None);
    }

    #[test]
    fn a_playing_button_counts_down() {
        let show = model(board());
        let button = &show.pages()[0].buttons[0];
        let mut state = RunState {
            active: vec![Active {
                cue: button.cue_id().unwrap(),
                elapsed: 2.0,
                remaining: Some(4.0),
                progress: 0.33,
                ..Active::default()
            }],
            ..RunState::default()
        };
        let look = ButtonLook::of(button, &show, &state);
        assert_eq!(look.doing, Doing::Runs);
        assert_eq!(look.status, format!("\u{2212}{}", format::time(Some(4.0))));
        assert!(look.progress.is_some());
        state.active[0].paused = true;
        assert_eq!(ButtonLook::of(button, &show, &state).doing, Doing::Paused);
        assert!(ButtonLook::of(button, &show, &state).label().contains(&t!("status.paused")));
    }

    /// A live cue until it is stopped counts up, and says so when nothing is heard of its input.
    #[test]
    fn a_live_button_shows_its_time_or_the_missing_signal() {
        let mut show = board();
        let ButtonContent::Cue(cue) = &mut show.soundboard[0].buttons[0].content else { panic!("a cue") };
        cue.kind = jq_show::CueKind::Live(jq_show::LiveCue::new("mic"));
        let id = cue.id;
        let show = model(show);
        let look = |dry| {
            let live = Some(jq_core::LiveState { dry });
            let active = vec![Active { cue: id, elapsed: 2.0, live, ..Active::default() }];
            let state = RunState { active, ..RunState::default() };
            ButtonLook::of(&show.pages()[0].buttons[0], &show, &state)
        };
        assert_eq!((look(false).status, look(false).bad), (format::time(Some(2.0)), false));
        assert_eq!((look(true).status, look(true).bad), (t!("status.no_signal"), true));
        assert_eq!(look(true).doing, Doing::Runs);
    }

    #[test]
    fn a_button_is_lit_while_it_sounds() {
        for color in [None, Some("#3366cc".to_owned())] {
            let face = |doing| Face::of(&ButtonLook { color: color.clone(), doing, ..ButtonLook::default() });
            let rests = face(Doing::Nothing);
            for doing in [Doing::Runs, Doing::FadesOut] {
                assert!(face(doing).fill.l > rests.fill.l && face(doing).played.l > rests.played.l);
            }
            assert_eq!((face(Doing::Paused), face(Doing::Waits)), (rests, rests));
        }
    }

    #[test]
    fn colours_are_dark_enough_for_the_text() {
        let face = |color: Option<&str>| {
            Face::of(&ButtonLook { color: color.map(str::to_owned), ..ButtonLook::default() })
        };
        let yellow = face(Some("#ffff00"));
        assert!(yellow.fill.l < 0.3 && yellow.played.l < 0.4);
        assert_eq!(face(Some("#808080")).fill.s, 0.0);
        assert_eq!(face(Some("nonsense")), face(None));
    }
}
