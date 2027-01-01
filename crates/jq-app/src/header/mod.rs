//! The header, which doubles as the title bar (the window has no system one). Row 1: the app menu, the show's name (its
//! menu), undo/redo, save with the unsaved mark; the clock in the middle; the window's buttons. The row is the window's
//! title bar ([`drag`]), the window buttons being the caption's buttons, keep awake left of them. Row 2: Edit/Show (or
//! the lock), the stopwatches, the state of the two computers (`redundancy::RedundancyStatus`, with a second one), the
//! audio device, the layout menu and settings. The app menu, the show menu (a popover), the audio menu (a popover), the
//! layout menu and the stopwatches' popovers are modules of their own; the settings button opens the settings dialog.

mod app_menu;
mod audio;
mod audio_menu;
pub mod drag;
mod layout_menu;
mod show_menu;
mod stopwatches;
pub mod window_controls;

use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, Entity, FontWeight, Role, Stateful, Task, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_core::TimecodeState;

use crate::assets::Icon;
use crate::cue::cue_label;
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::layout::Mode;
use crate::model::{KeepAlive, RunState, ShowModel};
use crate::panels::cues::entries::ctrl;
use crate::redundancy::RedundancyStatus;
use crate::stopwatches::watches;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::timecode::address_now;
use crate::widgets::{
    PopoverExt, Side, Tip, TipExt, Toggle, ToggleLook, button, icon, icon_button, pill_button, switch,
    toggle_group_with,
};
use app_menu::app_menu;
use audio::{AudioStatus, audio_status};
use audio_menu::AudioMenu;
use drag::{Moving, title_bar};
use layout_menu::layout_menu;
use show_menu::ShowMenu;
use stopwatches::watch_button;
use window_controls::window_controls;

/// How long "Saved" stays after saving.
const SAVED_FOR: Duration = Duration::from_secs(2);

/// How long the unsaved mark waits for the answer of a save; with a disk that takes longer it shows again.
const SAVING_FOR: Duration = Duration::from_secs(1);

pub struct Header {
    store: Entity<Store>,
    redundancy: Entity<RedundancyStatus>,
    /// Row 1 moves the window.
    moving: Moving,
    /// The last save that worked, for "Saved".
    saved: Option<Instant>,
    /// When the save was asked for that has not been answered.
    saving: Option<Instant>,
    /// Redraws the clock every second.
    _ticker: Task<()>,
}

/// What row 1 offers beside the name, from the show's state.
#[derive(Debug, PartialEq, Eq)]
pub struct Controls {
    /// Undo and redo are shown (edit mode).
    pub history: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Save is shown: in edit mode, and in show mode while there is something to save.
    pub save: bool,
    pub dirty: bool,
    /// "Saved" is shown.
    pub saved: bool,
    /// Show mode is locked in the show: the lock in place of the Edit/Show switch.
    pub locked: bool,
    pub mode: Mode,
}

impl Controls {
    /// `saving`: a save was just asked for. The unsaved mark waits for its answer: the field it sent first is an edit,
    /// which the show reports as unsaved a moment before the save's answer.
    pub fn of(show: &ShowModel, just_saved: bool, saving: bool) -> Self {
        let view = &show.view;
        let show_mode = show.mode() == Mode::Show;
        // The copy of another computer's show is saved there, as long as that one is in control.
        let can_save = !(show.guided && view.is_copy);
        Self {
            history: !show_mode,
            can_undo: view.can_undo,
            can_redo: view.can_redo,
            save: can_save && (!show_mode || view.dirty),
            dirty: can_save && view.dirty && !saving,
            saved: just_saved && !view.dirty,
            locked: view.show.show_mode_locked && !show.guided,
            mode: if show_mode { Mode::Show } else { Mode::Edit },
        }
    }
}

impl Header {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                // At the turn of the second, so the clock ticks with the system's.
                let into = jiff::ZonedDateTime::now().millisecond().unsigned_abs();
                let wait = Duration::from_millis(u64::from(1000 - into.min(999)));
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let redundancy = cx.new(|cx| RedundancyStatus::new(store.clone(), cx));
        Self { store, redundancy, moving: Moving::default(), saved: None, saving: None, _ticker: ticker }
    }

    fn just_saved(&self) -> bool {
        self.saved.is_some_and(|at| at.elapsed() < SAVED_FOR)
    }

    /// The clock's redraw every second shows when this ends.
    fn just_saving(&self) -> bool {
        self.saving.is_some_and(|at| at.elapsed() < SAVING_FOR)
    }

    /// Saves the show (the save button, the app menu, Ctrl+S); what the focused field holds is sent first and the field
    /// keeps the focus, so typing goes on. "Saved" shows for a moment after.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = Some(Instant::now());
        crate::widgets::commit_typing_in_place(window, cx);
        let answer = crate::shows::save_show(&self.store, cx);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                cx.notify();
            });
            match answer {
                Ok(()) => {}
                // It was asked about.
                Err(e) if crate::shows::is_changed_elsewhere(&e) => return,
                Err(e) => {
                    store.update(cx, |store, cx| store.fail(e, cx));
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.saved = Some(Instant::now());
                cx.notify();
            });
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Undo or redo; what the focused field holds is sent first, so it is the newest change and not made after it.
    fn history(&self, op: EditOp, window: &mut Window, cx: &mut Context<Self>) {
        crate::widgets::commit_typing(window, cx);
        self.store.read(cx).send(|reply| Request::Edit(Box::new(op), reply), cx);
    }

    /// Row 1: menus, history and save; the clock in the middle; keep awake and the window's buttons.
    fn title_row(
        &self,
        show: Option<&ShowModel>,
        keep_awake: AnyElement,
        window_controls: Div,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let controls = show.map(|show| Controls::of(show, self.just_saved(), self.just_saving()));
        let view = show.map(|show| &show.view);
        let ctrl = t!("key.ctrl");
        // A menu's trigger occludes the drag area through a wrapper: occluding the button itself would also hide it
        // from the popover around it, which opens on a press of its own.
        let menu =
            div().flex().flex_none().occlude().child(app_menu(cx.entity().downgrade(), self.store.clone()));
        let mut left = div().flex().flex_1().min_w_0().items_center().gap(space(2.5)).child(menu);
        if let Some(view) = view {
            left = left.child(div().text_color(rgb(color::MUTED_FOREGROUND)).child("·")).child(
                div().flex().min_w_0().occlude().child(show_menu(view.name.clone(), self.store.clone())),
            );
        }
        if let Some(controls) = controls {
            left = left
                .when(controls.history, |this| {
                    this.child(
                        icon_button("undo", Icon::ArrowUUpLeft, 16.8, controls.can_undo)
                            .occlude()
                            .accessibility_label(t!("header.undo"))
                            .with_tip(
                                Tip::new(t!("header.undo")).keys(format!("{ctrl} + Z")).side(Side::Bottom),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.history(EditOp::Undo, window, cx)),
                            ),
                    )
                    .child(
                        icon_button("redo", Icon::ArrowUUpRight, 16.8, controls.can_redo)
                            .occlude()
                            .accessibility_label(t!("header.redo"))
                            .with_tip(
                                Tip::new(t!("header.redo")).keys(format!("{ctrl} + Y")).side(Side::Bottom),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.history(EditOp::Redo, window, cx)),
                            ),
                    )
                })
                .when(controls.save, |this| {
                    let (tip_text, label) = if controls.dirty {
                        (t!("header.save_dirty"), t!("header.save_dirty_label"))
                    } else {
                        (t!("common.save"), t!("common.save"))
                    };
                    this.child(
                        icon_button("save", Icon::FloppyDisk, 16.0, true)
                            .occlude()
                            .accessibility_label(label)
                            .with_tip(Tip::new(tip_text).keys(format!("{ctrl} + S")).side(Side::Bottom))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                            .when(controls.dirty, |this| {
                                // A 6 px dot in `fade` at the top right, ringed in `panel`.
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(0.0))
                                        .right(px(0.0))
                                        .size(px(10.0))
                                        .rounded(radius::FULL)
                                        .border_2()
                                        .border_color(rgb(color::PANEL))
                                        .bg(rgb(color::FADE)),
                                )
                            }),
                    )
                })
                .when(controls.saved, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text(text::XS)
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(t!("header.saved")),
                    )
                });
        }
        let clock = crate::format::time_of_day(jiff::ZonedDateTime::now().time());
        title_bar(div().id("title"), &self.moving)
            .flex()
            .gap(space(4.0))
            .px(space(5.0))
            .pt(space(2.5))
            .pb(space(1.5))
            .child(left)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .mono()
                    .text_size(text::XL.size)
                    .line_height(text::XL.size)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(clock),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_end()
                    .child(div().flex().flex_none().occlude().child(keep_awake))
                    .child(window_controls),
            )
    }

    /// The web remote's devices, shown while one is connected or asks to join (`text::XS`, on `hover` while hovered),
    /// in the fade colour while one waits, else muted; the tablet icon, the connected count and "+n" waiting. It opens
    /// the settings at the web remote tab.
    fn remote_badge(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        use jq_backend::remote::protocol::Role as ClientRole;
        let clients = &self.store.read(cx).remote.clients;
        let connected = clients.iter().filter(|client| client.connected > 0).count();
        let waiting = clients.iter().filter(|client| client.role == ClientRole::Pending).count();
        if connected == 0 && waiting == 0 {
            return None;
        }
        let mut tip = t!("header.remote_connected", count = connected);
        if waiting > 0 {
            tip = format!("{tip}\n{}", t!("header.remote_waiting", count = waiting));
        }
        let foreground = if waiting > 0 { color::FADE_SOFT } else { color::MUTED_FOREGROUND };
        Some(
            crate::widgets::button("remote-badge", foreground, Some(color::HOVER))
                .min_h(space(7.0))
                .px(space(1.5))
                .gap(space(1.5))
                .rounded(radius::MD)
                .text(text::XS)
                .accessibility_label(t!("header.remote_label"))
                .with_tip(Tip::new(tip).side(Side::Bottom))
                .on_click(cx.listener(|this, _, _, cx| {
                    let tab = Some(crate::dialogs::settings::SettingsTab::Remote);
                    this.store.update(cx, |store, cx| store.open_dialog(DialogKind::Settings(tab), cx))
                }))
                .child(icon(Icon::DeviceTablet, px(16.0)))
                .child(connected.to_string())
                .when(waiting > 0, |this| this.child(format!("+{waiting}"))),
        )
    }

    /// Row 2: the tools, at least 50 px high, wrapping.
    fn tool_row(
        &self,
        show: Option<&ShowModel>,
        state: &RunState,
        mode: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> Div {
        let row = div().flex().flex_wrap().items_center().gap(space(4.0)).min_h(px(50.0)).px(space(5.0));
        let row = row.pt(space(1.5)).pb(space(2.5));
        let Some(show) = show else {
            return row;
        };
        let view = &show.view;
        let controls = Controls::of(show, false, false);
        let row = if controls.locked {
            row.child(
                div()
                    .id("locked")
                    .flex()
                    .min_h(space(7.0))
                    .items_center()
                    .gap(space(1.5))
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .with_tip(Tip::new(t!("header.locked_tip")).side(Side::Bottom))
                    .child(icon(Icon::LockSimple, px(16.0)).text_color(rgb(color::MUTED_FOREGROUND)))
                    .child(t!("header.locked"))
                    .test_support(),
            )
        } else {
            row.children(mode)
        };
        let row = row.children(
            watches(view, state)
                .into_iter()
                .enumerate()
                .map(|(i, watch)| watch_button(i, watch, &self.store)),
        );
        let row = row.children(state.timecode.as_ref().map(|timecode| timecode_pill(timecode, show)));
        let row = row.children(self.remote_badge(cx));
        row.child(div().flex_1()).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space(3.5))
                .text(text::XS)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .when(RedundancyStatus::shown(self.store.read(cx)), |this| {
                    this.child(self.redundancy.clone())
                })
                .child({
                    let store = self.store.clone();
                    audio_status(AudioStatus::of(view)).popover(Anchor::TopRight, move |window, cx| {
                        let store = store.clone();
                        cx.new(|cx| AudioMenu::new(store, window, cx))
                    })
                })
                .child(layout_menu(self.store.clone()))
                .child(
                    pill_button("settings", Icon::GearSix)
                        .accessibility_label(t!("header.settings"))
                        .with_tip(Tip::new(t!("header.settings")).keys(ctrl(",")).side(Side::Bottom))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store
                                .update(cx, |store, cx| store.open_dialog(DialogKind::Settings(None), cx))
                        })),
                ),
        )
    }
}

/// The show menu's trigger, the show's name (medium) and a caret, on `hover` while hovered, and its popover, lined up
/// with the trigger's start.
fn show_menu(name: String, store: Entity<Store>) -> impl IntoElement {
    button("show-menu", color::FG, Some(color::HOVER))
        .min_w_0()
        .rounded(radius::MD)
        // Named by its text: the show's name.
        .accessibility_label(name.clone())
        .with_tip(Tip::new(t!("header.show_settings")).side(Side::Bottom))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space(1.0))
                .px(space(1.5))
                .py(space(0.5))
                .font_weight(FontWeight::MEDIUM)
                .child(div().min_w_0().truncate().child(name))
                .child(icon(Icon::CaretDown, px(16.0)).text_color(rgb(color::MUTED_FOREGROUND))),
        )
        .popover(Anchor::TopLeft, move |window, cx| {
            let store = store.clone();
            cx.new(|cx| ShowMenu::new(store, window, cx))
        })
}

impl Header {
    /// Keep awake: a pill bordered in `input` on `secondary`, with the switch; the tip says what it does or why it failed.
    fn keep_awake(&self, show: Option<&ShowModel>, switch: AnyElement, cx: &Context<Self>) -> AnyElement {
        let Some(show) = show else { return div().into_any_element() };
        let keep_alive = &show.view.keep_alive;
        let (keep_label, keep_tip) = match keep_alive {
            KeepAlive::Failed(error) => {
                (t!("header.keep_awake_failed"), t!("header.keep_awake_error", error = error))
            }
            _ => (t!("header.keep_awake"), t!("header.keep_awake_tip")),
        };
        let enable = *keep_alive == KeepAlive::Off;
        div()
            .id("keep-awake")
            .flex()
            .flex_none()
            .min_h(space(7.0))
            .items_center()
            .gap(space(2.0))
            .pl(space(1.5))
            .pr(space(2.5))
            .rounded(radius::FULL)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::SECONDARY))
            .text(text::XS)
            .text_color(rgb(color::FG))
            .cursor_pointer()
            .with_tip(Tip::new(keep_tip).side(Side::Bottom))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store.read(cx).send(|reply| Request::SetKeepAwake(enable, reply), cx);
            }))
            .child(switch)
            .child(keep_label)
            .test_support()
            .into_any_element()
    }
}

/// The timecode that goes out now, in the look of a running stopwatch; the tip says of which cue it is. Nothing to click.
fn timecode_pill(timecode: &TimecodeState, show: &ShowModel) -> AnyElement {
    let of = match timecode.cue {
        Some(id) => show.cue(id).map_or_else(String::new, |cue| t!("timecode.of_cue", cue = cue_label(cue))),
        None => t!("timecode.of_test"),
    };
    let address = address_now(timecode, show);
    div()
        .id("timecode")
        .role(Role::Image)
        .aria_label(format!("{}: {address}", t!("timecode.title")))
        .flex()
        .flex_none()
        .min_h(space(7.0))
        .items_center()
        .gap(space(1.5))
        .px(space(2.5))
        .rounded(radius::FULL)
        .border_1()
        .border_color(rgb(color::INPUT))
        .text(text::XS)
        .text_color(rgb(color::FG))
        .with_tip(Tip::new(of).side(Side::Bottom))
        .child(icon(Icon::Clock, px(14.0)).text_color(rgb(color::GO)))
        .child(div().font_family(font::MONO).font_weight(FontWeight::SEMIBOLD).child(address))
        .test_support()
        .into_any_element()
}

/// Switches to `mode`.
fn set_mode(store: &Entity<Store>, mode: Mode, window: &mut Window, cx: &mut App) {
    // What a field holds goes first: in show mode the backend would refuse it.
    crate::widgets::commit_typing(window, cx);
    store.read(cx).send(|reply| Request::SetShowMode(mode == Mode::Show, reply), cx);
}

/// Switches between edit and show mode; a show locked in show mode stays there.
pub fn toggle_mode(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    let Some(show) = store.read(cx).show.as_ref().filter(|show| !show.view.show.show_mode_locked) else {
        return;
    };
    // (Where another computer is in control the backend refuses it.)
    let mode = match show.mode() {
        Mode::Edit => Mode::Show,
        Mode::Show => Mode::Edit,
    };
    set_mode(store, mode, window, cx);
}

/// The parts of the header that keep state between frames (their transitions), built before the store is read.
struct Parts {
    mode: Option<AnyElement>,
    switch: AnyElement,
}

impl Header {
    fn parts(&self, window: &mut Window, cx: &mut Context<Self>) -> Parts {
        let operated = self.store.read(cx).operated();
        let (mode, locked, keep_alive) = match self.store.read(cx).show.as_ref() {
            Some(show) => {
                let view = &show.view;
                (show.mode(), view.show.show_mode_locked && operated, view.keep_alive.clone())
            }
            None => (Mode::Show, false, KeepAlive::Off),
        };
        let store = self.store.clone();
        let mode = (!locked).then(|| {
            toggle_group_with(
                "mode",
                vec![
                    Toggle { value: Mode::Edit, label: t!("header.edit").into() },
                    Toggle { value: Mode::Show, label: t!("header.show").into() },
                ],
                Some(mode),
                ToggleLook { disabled: !operated, ..ToggleLook::default() },
                move |mode, window, cx| set_mode(&store, mode, window, cx),
                window,
                cx,
            )
            .aria_label(t!("header.mode"))
            .test_support()
            .into_any_element()
        });
        let failed = matches!(keep_alive, KeepAlive::Failed(_));
        let label = if failed { t!("header.keep_awake_failed") } else { t!("header.keep_awake") };
        // A failed keep-awake is switched off.
        let enable = keep_alive == KeepAlive::Off;
        let store = self.store.clone();
        let switch = switch(
            "keep-awake-switch",
            keep_alive == KeepAlive::Active,
            failed,
            label.into(),
            move |_, _, cx| store.read(cx).send(|reply| Request::SetKeepAwake(enable, reply), cx),
            window,
            cx,
        )
        .into_any_element();
        Parts { mode, switch }
    }
}

impl Render for Header {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parts = self.parts(window, cx);
        // Also keeps state (which button is hovered).
        let controls = window_controls(&self.store, window.is_maximized(), window, cx);
        let store = self.store.clone();
        let store = store.read(cx);
        let show = store.show.as_ref();
        let keep_awake = self.keep_awake(show, parts.switch, cx);
        let title = self.title_row(show, keep_awake, controls, cx);
        let tools = self.tool_row(show, &store.state, parts.mode, cx);
        div()
            .id("header")
            .flex()
            .flex_col()
            .flex_none()
            .bg(rgb(color::PANEL))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .child(title)
            .child(tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::View;

    #[test]
    fn edit_mode_offers_history_and_save() {
        let mut show = ShowModel::new(View { can_undo: true, ..View::default() });
        let controls = Controls::of(&show, false, false);
        assert_eq!(
            controls,
            Controls {
                history: true,
                can_undo: true,
                can_redo: false,
                save: true,
                dirty: false,
                saved: false,
                locked: false,
                mode: Mode::Edit,
            }
        );
        show.view.dirty = true;
        assert!(!Controls::of(&show, true, false).saved, "no \"Saved\" over newer changes");
        assert!(Controls::of(&show, false, false).dirty);
        assert!(!Controls::of(&show, false, true).dirty, "not while a save is under way");
        show.view.dirty = false;
        assert!(Controls::of(&show, true, false).saved);
    }

    #[test]
    fn show_mode_hides_history_and_saves_only_changes() {
        let mut show = ShowModel::new(View::default());
        show.view.settings.show_mode = true;
        show.view.show.show_mode_locked = true;
        let controls = Controls::of(&show, false, false);
        assert!(!controls.history && !controls.save && controls.locked);
        assert_eq!(controls.mode, Mode::Show);
        show.view.dirty = true;
        assert!(Controls::of(&show, false, false).save);
    }

    #[test]
    fn a_guided_computer_edits_nothing_and_saves_only_a_show_of_its_own() {
        let mut show = ShowModel::new(View { can_undo: true, dirty: true, ..View::default() });
        show.view.show.show_mode_locked = true;
        show.guided = true;
        let controls = Controls::of(&show, false, false);
        assert_eq!((controls.mode, controls.history, controls.locked), (Mode::Show, false, false));
        assert!(controls.save);
        show.view.is_copy = true;
        let controls = Controls::of(&show, false, false);
        assert!(!controls.save && !controls.dirty);
        show.guided = false;
        assert!(Controls::of(&show, false, false).save, "it leads: the show is its own now");
    }
}

#[cfg(test)]
mod render_tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};

    use super::*;
    use crate::model::View;

    fn header(cx: &mut TestAppContext, view: View) -> (gpui_kit::WindowHandle<Header>, Receiver<Request>) {
        let (store, rx) = crate::testing::store_of(view, cx);
        (cx.add_window(|_, cx| Header::new(store, cx)), rx)
    }

    /// The timecode that goes out stands beside the stopwatches, of a cue and of the test signal alike.
    #[gpui_kit::test]
    fn the_running_timecode_is_shown(cx: &mut TestAppContext) {
        let (window, _requests) = header(cx, View::default());
        let store = window.update(cx, |header, _, _| header.store.clone()).unwrap();
        let shown = |timecode: Option<TimecodeState>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store.state.timecode = timecode;
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("timecode").map(|pill| pill.label().unwrap_or_default().to_owned())
            })
            .unwrap()
        };
        assert_eq!(shown(None, cx), None);
        let test = TimecodeState { cue: None, frame: 90_012.4, per_sec: 25.0, sends: true };
        let label = shown(Some(test), cx).expect("a readout");
        assert!(label.contains("01:00:00:12"), "{label}");
    }

    /// The web remote's badge shows while a device asks to join or is connected, and opens the settings at the web
    /// remote tab.
    #[gpui_kit::test]
    fn the_remote_badge_opens_the_remote_settings(cx: &mut TestAppContext) {
        let (window, _requests) = header(cx, View::default());
        let store = window.update(cx, |header, _, _| header.store.clone()).unwrap();
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
                if let crate::store::StoreEvent::OpenDialog(DialogKind::Settings(tab)) = event {
                    seen.borrow_mut().push(*tab);
                }
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("remote-badge").is_none(), "no devices");
        })
        .unwrap();
        let registry = jq_backend::remote::Registry::new(Vec::new(), |_| {}, |_| {}, |_| {});
        registry.join("Tablet", None).unwrap();
        store.update(cx, |store, cx| {
            store.remote = registry.status();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("remote-badge", cx);
        })
        .unwrap();
        assert_eq!(*opened.borrow(), [Some(crate::dialogs::settings::SettingsTab::Remote)]);
    }

    /// Edit mode: undo, redo and save are there, undo sends its edit and a disabled redo nothing; the mode switch asks
    /// for show mode.
    #[gpui_kit::test]
    fn edit_mode_controls_send_their_requests(cx: &mut TestAppContext) {
        let view = View { name: "Show".into(), can_undo: true, ..View::default() };
        let (window, requests) = header(cx, view);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["undo", "redo", "save", "keep-awake"] {
                assert!(window.try_find(id).is_some(), "{id}");
            }
            // Redo is disabled (nothing to redo): its click goes nowhere.
            window.click("redo", cx);
            window.click("undo", cx);
            window.within("mode").click(("toggle", 1usize), cx);
        })
        .unwrap();
        // The replies' senders go with the requests, so nothing waits for them.
        assert!(matches!(requests.try_recv(), Ok(Request::Edit(op, _)) if matches!(*op, EditOp::Undo)));
        assert!(matches!(requests.try_recv(), Ok(Request::SetShowMode(true, _))));
        cx.run_until_parked();
    }

    /// A window button shows its glyph while the pointer is over it, and only that one.
    #[gpui_kit::test]
    fn window_buttons_show_their_glyph_on_hover(cx: &mut TestAppContext) {
        let (window, _requests) = header(cx, View { name: "Show".into(), ..View::default() });
        let glyphs = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                (0..3usize).map(|i| window.try_find(("window-glyph", i)).is_some()).collect::<Vec<_>>()
            })
            .unwrap()
        };
        assert_eq!(glyphs(cx), [false, false, false]);
        for (i, id) in ["window-Minimize", "window-Zoom", "window-Close"].into_iter().enumerate() {
            cx.update_window(window.into(), |_, window, cx| window.hover(id, cx)).unwrap();
            let shown = glyphs(cx);
            assert!(shown.iter().enumerate().all(|(glyph, shown)| *shown == (glyph == i)), "{id}: {shown:?}");
        }
        cx.update_window(window.into(), |_, window, cx| window.hover("keep-awake", cx)).unwrap();
        assert_eq!(glyphs(cx), [false, false, false], "the pointer left them");
        cx.run_until_parked();
    }

    /// Show mode without changes: no history and no save; a locked show shows the lock instead of the switch.
    #[gpui_kit::test]
    fn show_mode_hides_editing(cx: &mut TestAppContext) {
        let mut view = View { name: "Show".into(), ..View::default() };
        view.settings.show_mode = true;
        view.show.show_mode_locked = true;
        let (window, requests) = header(cx, view);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["undo", "redo", "save"] {
                assert!(window.try_find(id).is_none(), "{id}");
            }
            assert!(window.try_find("mode").is_none());
            assert!(window.try_find("locked").is_some());
            window.click("keep-awake", cx);
        })
        .unwrap();
        assert!(matches!(requests.try_recv(), Ok(Request::SetKeepAwake(true, _))));
        cx.run_until_parked();
    }

    /// In a short window the show menu stays below its trigger and scrolls, fitted to the room there.
    #[gpui_kit::test]
    fn the_show_menu_stays_below_its_trigger_in_a_short_window(cx: &mut TestAppContext) {
        let (window, _requests) = header(cx, View { name: "Show".into(), ..View::default() });
        // Where it rests, not where its opening slides it from.
        cx.update(|cx| cx.set_reduce_motion(true));
        let height = px(300.0);
        gpui_kit::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui_kit::size(px(1200.0), height));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("show-menu", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let trigger = window.find("show-menu").bounds();
            let panel = window.find("show-panel").bounds();
            assert!(panel.top() >= trigger.bottom(), "below the trigger: {panel:?} under {trigger:?}");
            assert!(panel.bottom() <= height, "inside the window (the content scrolls): {panel:?}");
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// The stopwatch's popover opens on its pill and starts it; the show and audio menus open their popovers, the
    /// app and layout menus their menus.
    #[gpui_kit::test]
    fn menus_and_popovers_open(cx: &mut TestAppContext) {
        let mut view = View { name: "Show".into(), ..View::default() };
        view.show.stopwatches =
            vec![jq_show::Stopwatch { id: "w".into(), name: "Pause".into(), countdown: None }];
        let (window, requests) = header(cx, view);
        for (trigger, opened) in
            [("app-menu", "menu"), ("show-menu", "show-panel"), ("audio", "audio-panel"), ("layout", "menu")]
        {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click(trigger, cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find(opened).is_some(), "{trigger} opens {opened}");
                // Closed again, as Esc does.
                window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
            })
            .unwrap();
            cx.run_until_parked();
            // Past its way out.
            cx.executor().advance_clock(crate::widgets::MOTION);
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("watch", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("watch-popover").is_some(), "the popover is open");
            window.click(("watch-toggle", 0usize), cx);
            window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::Control(jq_core::Control::Stopwatch { watch, action: jq_show::StopwatchAction::Start }))
                if watch == "w"
        ));
        // Taken out before parking: the audio menu's listing and the menus send nothing that waits.
        while requests.try_recv().is_ok() {}
        cx.run_until_parked();
    }

    /// The header above a text field.
    struct Page {
        header: Entity<Header>,
        field: Entity<crate::widgets::TextField>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.header.clone()).child(div().h(px(40.0)).child(self.field.clone()))
        }
    }

    /// The undo button sends what is being typed first, so that is what it takes back.
    #[gpui_kit::test]
    fn undo_sends_the_text_being_typed_first(cx: &mut TestAppContext) {
        let view = View { name: "Show".into(), can_undo: true, ..View::default() };
        let (store, rx) = crate::testing::store_of(view, cx);
        let window = cx.add_window(|window, cx| {
            let sender = store.read(cx).backend().clone();
            let field = cx.new(|cx| {
                let mut field = crate::widgets::TextField::new("Title", window, cx);
                field.on_change(move |_, _, _| drop(sender.send(Request::Action(jq_core::Action::StopAll))));
                field.show("Cue", false, window, cx);
                field
            });
            Page { header: cx.new(|cx| Header::new(store, cx)), field }
        });
        crate::testing::type_into_field(window, "Title", "Intro", cx);
        cx.update_window(window.into(), |_, window, cx| window.click("undo", cx)).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Request::Action(_))), "the text");
        assert!(matches!(rx.try_recv(), Ok(Request::Edit(op, _)) if matches!(*op, EditOp::Undo)));
        cx.run_until_parked();
    }
}
