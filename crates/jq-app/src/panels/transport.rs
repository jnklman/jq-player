//! Transport: GO, the next cue and the global stops, as a panel like any other.
//!
//! Laid out by the panel's width ([`MEDIUM`], [`WIDE`]): in one row where all fits (GO, the next cue, FADE ALL, PAUSE
//! ALL, STOP ALL); narrower, the next cue on top and all buttons in a row below it; in a narrow (portrait) panel the
//! next cue, GO and the three ALL buttons in a row each, the ALL buttons lower, their labels smaller and wrapping. The
//! width is measured while drawing, so a change of it shows from the next frame on.
//!
//! The next cue shows its number, title and script reference in fixed-height rows that never wrap, so stepping
//! through cues does not shift the layout; a control cue also what it acts on, and a cue whose file takes noticeably
//! long to load "loading". A GO dropped by the GO lockout flashes GO and says so under it. Under each button the
//! keys bound to it in the settings (an empty line where none is, so the labels line up). Every button is
//! fire-and-forget through the store; GO is disabled without a next cue.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, FontWeight, Pixels, Role, SharedString, Stateful, Task, TestSupportExt,
    Window, div, font, px, rgb, transparent_black,
};
use jq_core::Action;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::CueId;

use super::PanelId;
use super::frame::PanelFrame;
use crate::control::control_target;
use crate::cue::{type_color, type_label};
use crate::i18n::t;
use crate::keys::bound_keys;
use crate::model::ShowModel;
use crate::store::Store;
use crate::theme::{StyleExt, color, font as fonts, radius, space, text};
use crate::widgets::{
    Look, Tip, TipExt, acts_on_press, badge, baseline, by_key, measured_width, tracked, transport_button,
    transport_hint,
};

/// "loading" shows only once arming takes this long, so stepping through cues doesn't flash it.
const LOADING_DELAY: Duration = Duration::from_millis(400);
/// How long GO flashes after a GO was dropped.
const REJECTED_FLASH: Duration = Duration::from_millis(400);
/// The widths from which the panel takes the medium and the wide layout.
const MEDIUM: f32 = 640.0;
const WIDE: f32 = 960.0;

/// The layout for the panel's width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// The next cue, GO and the ALL buttons in a row each.
    Narrow,
    /// The next cue on top, all buttons in a row below.
    Medium,
    /// All in one row.
    Wide,
}

impl Shape {
    pub fn of(width: Pixels) -> Self {
        let width = f32::from(width);
        if width >= WIDE {
            Shape::Wide
        } else if width >= MEDIUM {
            Shape::Medium
        } else {
            Shape::Narrow
        }
    }
}

/// What the next-cue box shows.
#[derive(Debug, PartialEq)]
pub enum Next {
    Cue(NextCue),
    /// The playhead is past the last cue.
    EndOfList {
        /// A GO resets the show there (`go_resets_at_end`).
        resets: bool,
    },
    NoCues,
}

#[derive(Debug, PartialEq)]
pub struct NextCue {
    pub id: CueId,
    pub number: String,
    /// The title, "(untitled)" without one.
    pub title: String,
    /// The title as the cue has it, for the tooltip.
    pub tip: String,
    pub script_ref: String,
    /// A control cue: its type and what it acts on ("Fade → 3 Musik"), in its type's colour.
    pub controls: Option<(String, u32)>,
}

impl Next {
    pub fn of(show: Option<&ShowModel>, playhead: Option<CueId>) -> Self {
        let Some(show) = show else {
            return Next::NoCues;
        };
        match playhead.and_then(|id| show.cue(id)) {
            Some(cue) => {
                let controls = cue
                    .kind
                    .control_kind()
                    .is_some()
                    .then(|| control_target(show, cue))
                    .flatten()
                    .map(|target| (format!("{} {target}", type_label(cue)), type_color(&cue.kind)));
                Next::Cue(NextCue {
                    id: cue.id,
                    number: cue.number.clone(),
                    title: if cue.title.is_empty() { t!("group.untitled") } else { cue.title.clone() },
                    tip: cue.title.clone(),
                    script_ref: cue.script_ref.clone(),
                    controls,
                })
            }
            None if show.view.show.cues.is_empty() => Next::NoCues,
            None => Next::EndOfList { resets: show.view.settings.go_resets_at_end },
        }
    }

    fn id(&self) -> Option<CueId> {
        match self {
            Next::Cue(cue) => Some(cue.id),
            _ => None,
        }
    }
}

/// The lines under the buttons: their keys, FADE ALL's with its time.
#[derive(Debug, PartialEq)]
pub struct Hints {
    pub go: String,
    pub fade: String,
    pub pause: String,
    pub stop: String,
}

impl Hints {
    /// The pause button toggles, so a key that only pauses or only resumes counts when it fits (`resumes`); the
    /// stop button stops at once, so without a key of its own it shows the panic key (Esc). A dropped GO says so in
    /// place of GO's keys.
    pub fn of(keys: &[KeyBinding], fade_all: f64, resumes: bool, rejected: bool) -> Self {
        let fade_keys = bound_keys(keys, &[ControlAction::FadeAll]);
        let pause = if resumes { ControlAction::ResumeAll } else { ControlAction::PauseAll };
        Self {
            go: if rejected { t!("transport.too_fast") } else { bound_keys(keys, &[ControlAction::Go]) },
            fade: if fade_keys.is_empty() {
                crate::format::secs(fade_all)
            } else {
                format!("{fade_keys} · {}", crate::format::secs(fade_all))
            },
            pause: bound_keys(keys, &[ControlAction::TogglePauseAll, pause]),
            stop: bound_keys(keys, &[ControlAction::StopAll, ControlAction::Panic]),
        }
    }
}

pub struct Transport {
    store: Entity<Store>,
    /// The panel's inner width as last drawn.
    width: Option<Pixels>,
    /// The next cue and whether its file was ready, as last seen.
    next: Option<CueId>,
    armed: bool,
    /// The next cue has been loading for [`LOADING_DELAY`].
    slow_load: bool,
    _loading: Option<Task<()>>,
    /// `go_rejected` as last seen: from the moment the panel opened, so it does not flash for old rejections.
    seen_rejected: u32,
    rejected: bool,
    _flash: Option<Task<()>>,
}

impl Transport {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        let seen_rejected = store.read(cx).state.go_rejected;
        let mut this = Self {
            store,
            width: None,
            next: None,
            armed: true,
            slow_load: false,
            _loading: None,
            seen_rejected,
            rejected: false,
            _flash: None,
        };
        this.sync(cx);
        this
    }

    /// Follows the state: restarts the loading delay when the next cue or its readiness changes, flashes GO when
    /// a GO was dropped.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let state = &store.state;
        let next = Next::of(store.show.as_ref(), state.playhead).id();
        let (armed, rejected) = (state.playhead_armed, state.go_rejected);
        if (next, armed) != (self.next, self.armed) {
            (self.next, self.armed) = (next, armed);
            self.slow_load = false;
            self._loading = (next.is_some() && !armed).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(LOADING_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        this.slow_load = true;
                        cx.notify();
                    });
                })
            });
        }
        if rejected > self.seen_rejected {
            self.rejected = true;
            self._flash = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REJECTED_FLASH).await;
                let _ = this.update(cx, |this, cx| {
                    this.rejected = false;
                    cx.notify();
                });
            }));
        }
        self.seen_rejected = rejected;
    }

    fn act(&self, action: Action, cx: &App) {
        self.store.read(cx).act(action);
    }

    /// The next-cue box: its rows in the middle, on `secondary` with a rounded border in `input`.
    fn next_box(&self, next: &Next, window: &Window) -> Stateful<Div> {
        // The caller sizes the box and makes it findable (`test_support` comes after the sizing).
        let heading = t!("transport.next_cue").to_uppercase();
        let mut top = div().flex().h(space(5.0)).min_w_0().items_center().gap(space(2.0)).child(
            label("next-heading", heading.clone())
                .flex_none()
                .text_size(px(11.0))
                .line_height(px(11.0 * 20.0 / 14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(tracked(
                    &heading,
                    weighted(fonts::SANS, FontWeight::SEMIBOLD),
                    px(11.0),
                    px(11.0 * 20.0 / 14.0),
                    px(1.0),
                    window,
                )),
        );
        let mut middle = div().flex().h(space(9.0)).min_w_0().items_start().gap(space(3.5));
        let mut script_ref = String::new();
        match next {
            Next::Cue(cue) => {
                if let Some((controls, foreground)) = &cue.controls {
                    top = top.child(
                        badge("next-controls", controls.clone(), *foreground)
                            .flex_initial()
                            .with_tip(Tip::new(controls.clone()))
                            .test_support(),
                    );
                }
                if !self.armed && self.slow_load {
                    top = top.child(
                        badge("next-loading", t!("transport.loading"), color::STOP_SOFT)
                            .flex_none()
                            .with_tip(Tip::new(t!("transport.loading_tip")))
                            .test_support(),
                    );
                }
                let (number, title) = number_and_title(&cue.number, &cue.title, window);
                middle = middle.child(number.test_support()).child(
                    if cue.tip.is_empty() { title } else { title.with_tip(Tip::new(cue.tip.clone())) }
                        .test_support(),
                );
                script_ref = cue.script_ref.clone();
            }
            Next::EndOfList { resets: true } => {
                let (end, resets) = number_and_title(&t!("cuelist.end"), &t!("transport.end_resets"), window);
                middle = middle.child(end.test_support()).child(resets.test_support());
            }
            empty @ (Next::EndOfList { resets: false } | Next::NoCues) => {
                let text = if *empty == Next::NoCues {
                    t!("transport.no_cues")
                } else {
                    t!("transport.end_of_list")
                };
                middle = middle.child(
                    label("next-empty", text.clone())
                        .min_w_0()
                        .text(text::XL2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(div().truncate().child(text))
                        .test_support(),
                );
            }
        }
        div()
            .id("next")
            .flex()
            .flex_col()
            .justify_center()
            .gap(space(1.5))
            .min_w_0()
            .rounded(radius::XL)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::SECONDARY))
            .px(px(18.0))
            .py(space(3.5))
            .child(top)
            .child(middle)
            .child(
                label("next-ref", script_ref.clone())
                    .test_support()
                    .h(space(5.0))
                    .min_w_0()
                    .text_size(px(15.0))
                    .line_height(space(5.0))
                    .text_color(rgb(color::FG_2))
                    .child(div().truncate().child(script_ref)),
            )
    }
}

/// The next cue's number and title, or what stands in their place, on one baseline.
fn number_and_title(number: &str, title: &str, window: &Window) -> (Stateful<Div>, Stateful<Div>) {
    let (number_line, title_line) = (space(9.0), text::XL2.line);
    let number_base = baseline(window, number, fonts::MONO, px(28.0), number_line);
    let title_base = baseline(window, title, fonts::SANS, text::XL2.size, title_line);
    let shift = number_base - title_base;
    let number = label("next-number", number.to_owned())
        .flex_none()
        .mt((-shift).max(px(0.0)))
        .mono()
        .text_size(px(28.0))
        .line_height(number_line)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color::PRIMARY))
        .child(number.to_owned());
    let title = label("next-title", title.to_owned())
        .min_w_0()
        .mt(shift.max(px(0.0)))
        .text_size(text::XL2.size)
        .line_height(title_line)
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().truncate().child(title.to_owned()));
    (number, title)
}

/// A box with a text, which it gives accessibility clients (GPUI's plain text is not in their tree).
fn label(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text: SharedString = text.into();
    div().id(id).when(!text.is_empty(), |this| this.role(Role::Label).aria_value(text))
}

/// `family` in `weight`.
fn weighted(family: &'static str, weight: FontWeight) -> gpui_kit::Font {
    gpui_kit::Font { weight, ..font(family) }
}

impl Render for Transport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shape = self.width.map_or(Shape::Wide, Shape::of);
        let store = self.store.read(cx);
        let state = &store.state;
        let next = Next::of(store.show.as_ref(), state.playhead);
        let (keys, fade_all) = store
            .show
            .as_ref()
            .map_or((&[][..], 5.0), |show| (&show.view.settings.keys[..], show.view.settings.fade_all));
        let resumes = state.resumes();
        let hints = Hints::of(keys, fade_all, resumes, self.rejected);
        let can_go = matches!(next, Next::Cue(_) | Next::EndOfList { resets: true });
        // Of a computer that is not in control they look disabled, but a press is still sent: refused, it lights up the redundancy indicator.
        let operated = store.operated();
        let look = move |look: Look| if operated { look } else { look.disabled() };
        let next_box = self.next_box(&next, window);

        let go_label = t!("action.go");
        let go_name = name(&go_label, &hints.go);
        let pressed = |action: Action| {
            let store = self.store.clone();
            move |cx: &mut App| store.read(cx).act(action)
        };
        let go = transport_button("go", look(Look::GO), go_name, can_go, self.rejected, window, cx);
        let go = acts_on_press(go, can_go, pressed(Action::Go))
            .when(!operated, |this| this.cursor_not_allowed())
            .on_click(cx.listener(|this, e, _, cx| {
                if by_key(e) {
                    this.act(Action::Go, cx);
                }
            }))
            .child(tracked(
                &go_label,
                weighted(fonts::SANS, FontWeight::BOLD),
                px(34.0),
                px(34.0 * 20.0 / 14.0),
                px(2.0),
                window,
            ))
            .child(transport_hint(hints.go));

        // The ALL buttons (FADE, PAUSE, STOP ALL), equally wide; in a narrow panel the label wraps instead of
        // overflowing. Below GO (narrow) they are lower and smaller, so the panel doesn't take the whole height.
        let all_text = if shape == Shape::Narrow { 15.0 } else { 17.0 };
        let all_button = |id: &'static str,
                          own: Look,
                          label: String,
                          // The other label of a button that changes it (PAUSE/RESUME ALL): reserved, so the
                          // button keeps its width.
                          other: Option<String>,
                          hint: String,
                          action: Action,
                          window: &mut Window,
                          cx: &mut Context<Self>| {
            let button = transport_button(id, look(own), name(&label, &hint), true, false, window, cx);
            acts_on_press(button, true, pressed(action))
                .when(!operated, |this| this.cursor_not_allowed())
                .on_click(cx.listener(move |this, e, _, cx| {
                    if by_key(e) {
                        this.act(action, cx);
                    }
                }))
                .min_w_0()
                .px(space(2.0))
                .when(shape == Shape::Narrow, |this| this.min_h(space(16.0)))
                .when(shape == Shape::Wide, |this| this.flex_none().min_w(space(30.0)))
                .when(shape != Shape::Wide, |this| this.flex_1().flex_basis(px(0.0)))
                .child(
                    div()
                        .text_center()
                        .text_size(px(all_text))
                        .line_height(px(all_text * 1.25))
                        .whitespace_normal()
                        .child(label)
                        .when_some(other, |this, other| {
                            this.child(
                                div().h_0().overflow_hidden().text_color(transparent_black()).child(other),
                            )
                        }),
                )
                .child(transport_hint(hint).text_center())
        };
        let (pause_label, pause_other) = if resumes {
            (t!("action.resume_all"), t!("action.pause_all"))
        } else {
            (t!("action.pause_all"), t!("action.resume_all"))
        };
        let fade = all_button(
            "fade-all",
            Look::FADE,
            t!("action.fade_all"),
            None,
            hints.fade,
            Action::FadeAll,
            window,
            cx,
        );
        let pause = all_button(
            "pause-all",
            Look::PAUSE,
            pause_label,
            Some(pause_other),
            hints.pause,
            Action::TogglePauseAll,
            window,
            cx,
        );
        let stop = all_button(
            "stop-all",
            Look::STOP,
            t!("action.stop_all"),
            None,
            hints.stop,
            Action::StopAll,
            window,
            cx,
        );

        let grid =
            div().id("transport-grid").flex().gap(space(3.0)).px(space(4.0)).py(space(3.0)).test_support();
        let grid = match shape {
            Shape::Wide => grid
                .flex_row()
                .child(go.flex_none().min_w(space(50.0)))
                .child(next_box.flex_1().test_support())
                .child(fade)
                .child(pause)
                .child(stop),
            Shape::Medium => grid.flex_col().child(next_box.test_support()).child(
                div()
                    .flex()
                    .gap(space(3.0))
                    .child(go.flex_grow(2.0).flex_basis(px(0.0)).min_w(px(200.0)))
                    .child(fade)
                    .child(pause)
                    .child(stop),
            ),
            Shape::Narrow => grid
                .flex_col()
                .child(next_box.test_support())
                .child(go)
                .child(div().flex().gap(space(3.0)).child(fade).child(pause).child(stop)),
        };

        PanelFrame::new(PanelId::Transport.title())
            .panel(PanelId::Transport)
            .fit()
            .child(div().relative().child(measured_width(|this: &mut Self| &mut this.width, cx)).child(grid))
    }
}

/// A button's name for accessibility clients: its label and its hint.
fn name(label: &str, hint: &str) -> String {
    if hint.is_empty() { label.to_owned() } else { format!("{label} {hint}") }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WindowHandle};
    use jq_backend::backend::Request;

    use jq_core::keys::default_keys;
    use jq_show::{Cue, CueKind, Show};

    use super::*;
    use crate::model::{Active, View};

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Scene(Default::default()));
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    fn show(cues: Vec<Cue>) -> ShowModel {
        ShowModel::new(View {
            name: "Show".into(),
            show: Show { cues, ..Show::default() },
            ..View::default()
        })
    }

    #[test]
    fn shapes_follow_the_width() {
        assert_eq!(Shape::of(px(500.0)), Shape::Narrow);
        assert_eq!(Shape::of(px(640.0)), Shape::Medium);
        assert_eq!(Shape::of(px(959.0)), Shape::Medium);
        assert_eq!(Shape::of(px(960.0)), Shape::Wide);
    }

    #[test]
    fn the_next_cue() {
        let mut ref_cue = cue("1", "");
        ref_cue.script_ref = "p. 3".into();
        let show = show(vec![ref_cue]);
        let id = show.view.show.cues[0].id;
        let Next::Cue(next) = Next::of(Some(&show), Some(id)) else { panic!("a cue") };
        assert_eq!((next.number.as_str(), next.script_ref.as_str()), ("1", "p. 3"));
        assert_eq!(next.title, t!("group.untitled"));
        assert_eq!(next.tip, "");
        assert_eq!(next.controls, None);
        assert_eq!(Next::of(Some(&show), None), Next::EndOfList { resets: false });
        assert_eq!(Next::of(Some(&super::tests::show(Vec::new())), None), Next::NoCues);
        assert_eq!(Next::of(None, None), Next::NoCues);
    }

    #[test]
    fn hints_name_the_bound_keys() {
        let keys = default_keys();
        let hints = Hints::of(&keys, 5.0, false, false);
        assert_eq!(hints.go, t!("key.space"));
        assert_eq!(hints.fade, format!("F · {}", crate::format::secs(5.0)));
        assert_eq!(hints.pause, t!("key.pause"));
        assert_eq!(hints.stop, t!("key.escape"));
        assert_eq!(Hints::of(&[], 2.5, true, true).go, t!("transport.too_fast"));
        assert_eq!(Hints::of(&[], 2.5, true, false).fade, crate::format::secs(2.5));
        assert_eq!(Hints::of(&[], 2.5, true, false).pause, "");
    }

    fn transport(
        cx: &mut TestAppContext,
        model: ShowModel,
    ) -> (WindowHandle<Transport>, Entity<Store>, Receiver<Request>) {
        let (store, rx) = crate::testing::store_on(model, cx);
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| Transport::new(store, cx)
        });
        (window, store, rx)
    }

    fn actions(rx: &Receiver<Request>) -> Vec<Action> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Action(action) => Some(action),
                _ => None,
            })
            .collect()
    }

    /// The buttons send their actions; GO is disabled without a next cue, and a click on it sends nothing.
    #[gpui_kit::test]
    fn buttons_send_their_actions(cx: &mut TestAppContext) {
        let (window, store, rx) = transport(cx, show(vec![cue("1", "One")]));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("go").disabled(), Some(true));
            window.click("go", cx);
            for id in ["fade-all", "pause-all", "stop-all"] {
                window.click(id, cx);
            }
        })
        .unwrap();
        assert_eq!(actions(&rx), [Action::FadeAll, Action::TogglePauseAll, Action::StopAll]);
        store.update(cx, |store, cx| {
            store.state.playhead = store.show.as_ref().map(|show| show.view.show.cues[0].id);
            store.state.playhead_armed = true;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_ne!(window.find("go").disabled(), Some(true));
            assert_eq!(window.find("next-number").value(), Some("1"));
            assert_eq!(window.find("next-title").value(), Some("One"));
            window.click("go", cx);
        })
        .unwrap();
        assert_eq!(actions(&rx), [Action::Go]);
    }

    /// Past the last cue GO is there if it resets the show, and the box says so.
    #[gpui_kit::test]
    fn go_resets_past_the_last_cue_if_set(cx: &mut TestAppContext) {
        let mut model = show(vec![cue("1", "One")]);
        model.view.settings.go_resets_at_end = true;
        let (window, _store, rx) = transport(cx, model);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("next-number").value(), Some(t!("cuelist.end").as_str()));
            assert_eq!(window.find("next-title").value(), Some(t!("transport.end_resets").as_str()));
            window.click("go", cx);
        })
        .unwrap();
        assert_eq!(actions(&rx), [Action::Go]);
    }

    /// They act as the mouse comes down, not again as it is let go, wherever that is; by the keys a click acts.
    #[gpui_kit::test]
    fn buttons_act_on_the_press(cx: &mut TestAppContext) {
        use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};
        let (window, store, rx) = transport(cx, show(vec![cue("1", "One")]));
        store.update(cx, |store, cx| {
            store.state.playhead = store.show.as_ref().map(|show| show.view.show.cues[0].id);
            cx.notify();
        });
        for (id, action) in [("go", Action::Go), ("stop-all", Action::StopAll)] {
            for slips in [px(0.0), px(300.0)] {
                let at = cx
                    .update_window(window.into(), |_, window, cx| {
                        window.render_frame(cx);
                        window.find(id).bounds().center()
                    })
                    .unwrap();
                let button = MouseButton::Left;
                let mut send = |event: PlatformInput| {
                    cx.update_window(window.into(), |_, window, cx| window.dispatch_event(event, cx))
                        .unwrap();
                    actions(&rx)
                };
                let down = MouseDownEvent { button, position: at, click_count: 1, ..Default::default() };
                assert_eq!(send(PlatformInput::MouseDown(down)), [action]);
                let position = at + point(px(0.0), slips);
                let up = MouseUpEvent { button, position, click_count: 1, ..Default::default() };
                assert_eq!(send(PlatformInput::MouseUp(up)), []);
            }
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..20 {
                if window.find("go").focused() == Some(true) {
                    break;
                }
                window.focus_next(cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("go").focused(), Some(true));
            window.press("enter", cx);
        })
        .unwrap();
        assert_eq!(actions(&rx), [Action::Go], "by the keys once");
    }

    /// PAUSE ALL turns into RESUME ALL while nothing plays and something is paused.
    #[gpui_kit::test]
    fn pause_all_resumes_what_is_paused(cx: &mut TestAppContext) {
        let model = show(vec![cue("1", "One")]);
        let running = model.view.show.cues[0].id;
        let (window, store, _rx) = transport(cx, model);
        let name = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.find("pause-all").label().map(str::to_owned)
            })
            .unwrap()
            .unwrap()
        };
        assert!(name(cx).starts_with(&t!("action.pause_all")));
        store.update(cx, |store, cx| {
            store.state.any_paused = true;
            store.state.active = vec![Active {
                cue: running,
                elapsed: 1.0,
                remaining: None,
                progress: 0.1,
                paused: true,
                ..Active::default()
            }];
            cx.notify();
        });
        assert!(name(cx).starts_with(&t!("action.resume_all")));
        store.update(cx, |store, cx| {
            store.state.active[0].paused = false;
            cx.notify();
        });
        assert!(name(cx).starts_with(&t!("action.pause_all")), "something still plays: pauses");
    }

    /// "loading" appears only after the delay; a dropped GO flashes GO for a moment, not for older rejections.
    #[gpui_kit::test]
    fn loading_and_the_lockout_flash(cx: &mut TestAppContext) {
        let model = show(vec![cue("1", "One")]);
        let first = model.view.show.cues[0].id;
        let (window, store, _rx) = transport(cx, model);
        let find = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).is_some()
            })
            .unwrap()
        };
        store.update(cx, |store, cx| {
            store.state.playhead = Some(first);
            store.state.playhead_armed = false;
            cx.notify();
        });
        assert!(!find(cx, "next-loading"));
        cx.executor().advance_clock(LOADING_DELAY);
        cx.run_until_parked();
        assert!(find(cx, "next-loading"));
        store.update(cx, |store, cx| {
            store.state.playhead_armed = true;
            store.state.go_rejected = 1;
            cx.notify();
        });
        assert!(!find(cx, "next-loading"));
        let go_name = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.find("go").label().map(str::to_owned).unwrap()
            })
            .unwrap()
        };
        assert!(go_name(cx).ends_with(&t!("transport.too_fast")));
        cx.executor().advance_clock(REJECTED_FLASH);
        cx.run_until_parked();
        assert!(!go_name(cx).ends_with(&t!("transport.too_fast")));
    }

    /// Wide: one row, GO left of the next cue; medium: the next cue on top, the buttons below with GO the widest;
    /// narrow: the next cue, GO and the ALL buttons (lower) in a row each.
    #[gpui_kit::test]
    fn the_layout_follows_the_width(cx: &mut TestAppContext) {
        let (window, _store, _rx) = transport(cx, show(vec![cue("1", "One")]));
        let bounds = |cx: &mut TestAppContext, width: f32| {
            cx.simulate_window_resize(window.into(), gpui_kit::size(px(width), px(800.0)));
            cx.update_window(window.into(), |_, window, cx| {
                // The first frame measures the width, the second lays out by it.
                window.render_frame(cx);
                window.render_frame(cx);
                ["go", "next", "fade-all", "pause-all", "stop-all"].map(|id| window.find(id).bounds())
            })
            .unwrap()
        };
        let [go, next, fade, pause, stop] = bounds(cx, 1400.0);
        assert!(go.right() < next.left() && next.right() < fade.left(), "{go:?} {next:?} {fade:?}");
        assert!(fade.right() < pause.left() && pause.right() < stop.left());
        assert_eq!(go.size.width, px(200.0));
        assert_eq!([go.top(), fade.top(), stop.top()], [next.top(); 3]);
        assert_eq!(go.size.height, next.size.height, "the row's height");

        let [go, next, fade, _, stop] = bounds(cx, 800.0);
        assert!(next.bottom() < go.top(), "{next:?} {go:?}");
        assert_eq!(go.top(), fade.top());
        assert!(go.size.width > fade.size.width);
        assert!((fade.size.width - stop.size.width).abs() < px(1.0), "equally wide");
        assert_eq!(fade.size.height, px(96.0));

        let [go, next, fade, pause, stop] = bounds(cx, 500.0);
        assert!(next.bottom() < go.top() && go.bottom() < fade.top(), "{next:?} {go:?} {fade:?}");
        assert_eq!(go.size.width, next.size.width);
        assert_eq!([pause.top(), stop.top()], [fade.top(); 2]);
        assert!((fade.size.width - stop.size.width).abs() < px(1.0), "equally wide");
        assert_eq!(fade.size.height, px(64.0));
    }

    /// Drawn at a new width, it is drawn again by itself, laid out for that width.
    #[gpui_kit::test]
    fn a_new_width_is_drawn_again(cx: &mut TestAppContext) {
        let (window, _store, _rx) = transport(cx, show(vec![cue("1", "One")]));
        let frame = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.simulate_next_frame(cx)
            })
            .unwrap()
        };
        assert!((0..10).any(|_| frame(cx) == 0), "it settles");
        cx.simulate_window_resize(window.into(), gpui_kit::size(px(500.0), px(800.0)));
        assert!(frame(cx) > 0, "another frame is asked for");
        assert!((0..10).any(|_| frame(cx) == 0), "it settles");
    }
}
