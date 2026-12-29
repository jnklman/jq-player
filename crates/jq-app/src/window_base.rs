//! What every window of the app has, the main window and each panel window ([`crate::panel_windows`]) alike: the
//! window's own focus, which the global keys go through and which comes back whenever the focused element is gone, so
//! they never stop working; the keys themselves (GO, the transport, the edit shortcuts: [`crate::keys`]); the dialog
//! host, the notices, the tooltips' layer, the warning that the keys don't reach the program ([`crate::no_focus`]) and the
//! taskbar button that blinks while the program needs the operator ([`crate::attention`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, DispatchPhase, Entity, FocusHandle, KeyDownEvent, KeyUpEvent, MouseDownEvent,
    Subscription, Window, canvas,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::Call;
use jq_core::keys::ControlAction;
use jq_core::{Action, EscapeMode};
use jq_show::CueId;

use crate::attention::Attention;
use crate::board;
use crate::commands;
use crate::dialogs::DialogKind;
use crate::dialogs::flag_note::FLAG_NOTE;
use crate::dialogs::settings::matrix::keeps_key;
use crate::keys::{Focused, Hotkeys, Key, Press, Situation, global_key, hotkeys, plays};
use crate::no_focus;
use crate::notices::Notices;
use crate::panels::PanelId;
use crate::panels::commands::{BLANK, COMMAND_LINE};
use crate::panels::cues::find::FIND_CUE;
use crate::store::{ClickKey, Store, StoreEvent};
use crate::widgets::{self, DialogHost};
use crate::workspace;

pub struct WindowBase {
    /// The window's own focus (see the module documentation).
    pub focus: FocusHandle,
    /// The open dialogs, inside the window's view so the global keys see every key while one is open.
    pub dialogs: Entity<DialogHost>,
    /// The notices, only in the main window: the backend's go there.
    pub notices: Option<Entity<Notices>>,
    /// The blinking of the window's taskbar button.
    #[cfg_attr(not(test), expect(dead_code, reason = "kept for its subscriptions"))]
    pub attention: Entity<Attention>,
    /// The last focus was placed by the pointer, not by Tab.
    pub pointer: Rc<Cell<bool>>,
    /// Cues started by a held hotkey with a release trigger, by key ([`Press::id`]): its release releases them.
    held: Rc<RefCell<HashMap<String, Vec<CueId>>>>,
    /// The window's edge as last set on the system's side: alert, overlay ([`no_focus::set_border`]).
    border: Cell<Option<(bool, bool)>>,
    _subscriptions: Vec<Subscription>,
}

impl WindowBase {
    /// The base of the window `cx`'s view is the root of; takes the window's focus. `notices`: the window shows them.
    pub fn new<V: 'static>(
        store: &Entity<Store>,
        notices: bool,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let dialogs = cx.new(|_| DialogHost::default());
        let pointer = Rc::new(Cell::new(false));
        let tabbing = pointer.clone();
        let (fallback, host) = (focus.clone(), dialogs.clone());
        let held = Rc::<RefCell<HashMap<String, Vec<CueId>>>>::default();
        let (holding, releasing) = (held.clone(), store.clone());
        let id = window.window_handle().window_id();
        no_focus::changed(id, window.is_window_active(), cx);
        let subscriptions = vec![
            // Back to the window (or to the open dialog, so Tab stays in it) when what had the focus is gone.
            cx.on_focus_lost(window, move |_, window, cx| {
                let focus = host.read(cx).fallback_focus().unwrap_or_else(|| fallback.clone());
                window.focus(&focus, cx);
            }),
            // Tab is bound (gpui-base's Root moves the focus), so no key listener sees it.
            cx.intercept_keystrokes(move |e, _, cx| {
                widgets::key_pressed(&e.keystroke, cx);
                if e.keystroke.key == "tab" {
                    tabbing.set(false);
                }
            }),
            // The window lost the keys: nothing will tell when a held key is let go.
            cx.observe_window_activation(window, move |_, window, cx| {
                no_focus::changed(id, window.is_window_active(), cx);
                window.refresh();
                if !window.is_window_active() {
                    release(&releasing, holding.borrow_mut().drain().flat_map(|(_, cues)| cues), cx);
                }
            }),
            cx.on_release(move |_, cx| no_focus::changed(id, false, cx)),
        ];
        let attention = {
            let (store, dialogs) = (store.clone(), dialogs.clone());
            cx.new(|cx| Attention::new(store, dialogs, notices, window, cx))
        };
        Self {
            focus,
            dialogs,
            attention,
            notices: notices.then(|| cx.new(|cx| Notices::new(store.clone(), cx))),
            pointer,
            held,
            border: Cell::new(None),
            _subscriptions: subscriptions,
        }
    }

    /// Takes a global key before the focused element (capture phase): marked handled, so a focused button does not
    /// turn its release into a click, and kept from everything below. The keys that belong to the main window (save,
    /// save as, new, open and close show, full screen) are returned for the window to run.
    pub fn on_key(
        &self,
        store: &Entity<Store>,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Option<Key> {
        crate::key_labels::learn(&Press::of(&e.keystroke), cx);
        // A key field records this press.
        if widgets::capturing(cx) {
            return None;
        }
        let current = store.read(cx);
        // Without a show no key acts.
        let show = current.show.as_ref()?;
        let settings = &show.view.settings;
        let in_menu = window
            .context_stack()
            .iter()
            .any(|context| context.contains("PopupMenu") || context.contains("PopoverContent"));
        let modifiers = &e.keystroke.modifiers;
        let escape =
            e.keystroke.key == "escape" && !(modifiers.control || modifiers.platform || modifiers.alt);
        let closes = escape && settings.escape == EscapeMode::CloseFirst;
        // Esc closes an open menu or popover instead of panicking if the settings say so.
        if closes && in_menu {
            window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
            window.prevent_default();
            cx.stop_propagation();
            return None;
        }
        let dialogs = self.dialogs.read(cx);
        // So does the topmost dialog, if Esc closes it (a question only with an answer for Esc).
        if closes && let Some(close) = dialogs.escape(cx) {
            window.prevent_default();
            cx.stop_propagation();
            if !e.is_held {
                close(window, cx);
            }
            return None;
        }
        // And the field that finds a cue, while it has the focus.
        let within = |name| window.context_stack().iter().any(|context| context.contains(name));
        let noting = within(FIND_CUE) || within(FLAG_NOTE) || within(COMMAND_LINE);
        let blank = within(BLANK);
        if closes && within(FIND_CUE) {
            window.prevent_default();
            cx.stop_propagation();
            window.blur(cx);
            store.update(cx, |_, cx| cx.emit(StoreEvent::CloseFind));
            return None;
        }
        // And the command line with something typed, which it keeps.
        if closes && within(COMMAND_LINE) && !blank {
            window.prevent_default();
            cx.stop_propagation();
            window.focus(&self.focus, cx);
            return None;
        }
        let in_dialog = dialogs.is_open();
        let tabbed = !self.pointer.get() && dialogs.control_focused(window, cx);
        // A panel divider reached with Tab keeps its keys as a field does; a clicked one leaves them.
        let divider =
            window.context_stack().iter().any(|context| context.contains(workspace::DIVIDER_CONTEXT));
        // A curve being drawn keeps those that move and remove its points.
        let points = within(crate::curve::editor::PLOT_CONTEXT)
            && matches!(e.keystroke.key.as_str(), "up" | "down" | "left" | "right" | "delete" | "backspace");
        // The routing matrix those that move in it and set its levels.
        let crosspoints = within(crate::dialogs::settings::matrix::CONTEXT)
            && !(modifiers.control || modifiers.platform || modifiers.alt)
            && keeps_key(&e.keystroke.key, show.mode() == crate::layout::Mode::Edit);
        // A fader, slider or row of choices (toggle group, tabs) reached with Tab the keys that move it or in it, but for
        // one that is set to GO or panic (a presenter's remote sends Page Down).
        let key = e.keystroke.key.as_str();
        let moves = ((within(widgets::FADER) && widgets::fader_keeps(key))
            || (within(widgets::ROW) && widgets::row_keeps(key)))
            && !self.pointer.get()
            && !modifiers.modified()
            && !plays(&settings.keys, &Press::of(&e.keystroke));
        let focused = if points || crosspoints || moves || (divider && !self.pointer.get()) {
            Focused::TextField
        } else {
            Focused::of(window, tabbed)
        };
        let now = Situation {
            mode: show.mode(),
            focused,
            keys: &settings.keys,
            show: &show.view.show,
            selected: current.target_cue(),
            has_selection: match current.board {
                Some(_) => current.picked_button().is_some(),
                None => !current.selected().is_empty(),
            },
            on_board: current.board.is_some(),
            noting,
            blank,
            in_dialog,
            dialog_undo: dialogs.undo().is_some(),
            player: dialogs.player().is_some(),
        };
        let press = Press::of(&e.keystroke);
        let key = global_key(&press, &now)?;
        window.prevent_default();
        cx.stop_propagation();
        // A held key repeats only steps: GO only once per press.
        if e.is_held && !key.repeats() {
            return None;
        }
        match key {
            Key::Save
            | Key::SaveAs
            | Key::NewShow
            | Key::OpenShow
            | Key::CloseShow
            | Key::Ui(ControlAction::FullScreen) => {
                return Some(key);
            }
            Key::Ui(ControlAction::ToggleMode) => {
                crate::header::toggle_mode(store, window, cx);
                return None;
            }
            Key::Nothing => return None,
            _ => {}
        }
        if key == Key::Hotkey {
            self.start_hotkey(store, &press, cx);
            return None;
        }
        // The topmost dialog's own keys: its player, its draft's history.
        let dialogs = self.dialogs.read(cx);
        match key {
            Key::Player(key) => {
                if let Some(player) = dialogs.player() {
                    player(key, window, cx);
                }
                return None;
            }
            Key::Undo | Key::Redo if in_dialog => {
                if let Some(undo) = dialogs.undo() {
                    undo(key == Key::Redo, window, cx);
                }
                return None;
            }
            _ => {}
        }
        store.update(cx, |store, cx| match key {
            Key::Act(action) | Key::Step(action) => store.act(action),
            Key::Selected(action) => store.act_on_selected(action, cx),
            Key::TakeOver => {
                let call = Call::TakeOver { by_control: true };
                store.send(|reply| Request::Redundancy(call, reply), cx);
            }
            Key::Move(to, extend) => store.move_selection(to, extend, cx),
            Key::OnBoard(columns, rows) => board::step(store, columns, rows, cx),
            Key::Delete => commands::remove(store, false, cx),
            Key::OpenGroup(open) => store.open_selected(open, cx),
            Key::OpenGroups(open) => store.open_all(open, cx),
            Key::FocusGoto => cx.emit(StoreEvent::FocusGoto),
            Key::Find => cx.emit(StoreEvent::Find),
            Key::Ui(action) => run_own(store, action, cx),
            Key::LoadAt(cue) => store.open_dialog(DialogKind::LoadAt(cue), cx),
            Key::CueMenu => cx.emit(StoreEvent::CueMenu),
            Key::OpenSettings => store.open_dialog(DialogKind::Settings(None), cx),
            Key::Copy => commands::copy(store, cx),
            Key::Cut => commands::remove(store, true, cx),
            Key::Paste(linked) => commands::paste(store, linked, cx),
            Key::Duplicate(linked) => commands::duplicate(store, linked, cx),
            // Not while the soundboard has the selection, which holds one button.
            Key::SelectAll if store.board.is_some() => {}
            Key::SelectAll => commands::select_every_cue(store, cx),
            Key::Undo => commands::undo(store, false, cx),
            Key::Redo => commands::undo(store, true, cx),
            Key::Player(_)
            | Key::Hotkey
            | Key::Save
            | Key::SaveAs
            | Key::NewShow
            | Key::OpenShow
            | Key::CloseShow
            | Key::Nothing => {}
        });
        // Esc leaves a text field (the "Go to" field's `blur`), so the keys are the window's again.
        if key == Key::Act(jq_core::Action::Panic) && focused == Focused::TextField {
            window.focus(&self.focus, cx);
        }
        None
    }

    /// Does what the pressed hotkey is for: the actions of soundboard buttons, cues to start, a page to open; the cues with a release trigger are
    /// released when the key goes up.
    fn start_hotkey(&self, store: &Entity<Store>, press: &Press, cx: &gpui_kit::App) {
        let store = store.read(cx);
        let Some(show) = store.show.as_ref() else {
            return;
        };
        let mut releasing = Vec::new();
        let Hotkeys { actions, cues, page } = hotkeys(&show.view.show, press);
        for action in actions {
            store.act(action);
        }
        for (cue, releases) in cues {
            store.act(Action::StartCue(cue));
            if releases {
                releasing.push(cue);
            }
        }
        if let Some(page) = page {
            store.act(Action::OpenPage(page));
        }
        if !releasing.is_empty() {
            self.held.borrow_mut().insert(press.id(), releasing);
        }
    }

    /// A key went up: the cues its press started with a release trigger are released, whatever happened to the
    /// modifiers meanwhile. Capture phase, so nothing focused keeps it.
    pub fn on_key_up(&self, store: &Entity<Store>, e: &KeyUpEvent, cx: &mut gpui_kit::App) {
        if let Some(key) = ClickKey::of(&e.keystroke.key) {
            store.update(cx, |_, cx| cx.emit(StoreEvent::ClickKeyUp(key)));
        }
        let cues = self.held.borrow_mut().remove(&Press::of(&e.keystroke).id());
        if let Some(cues) = cues {
            release(store, cues, cx);
        }
    }

    /// Notes what kind of input came last, for the focus rings; before anything inside is built.
    pub fn track(window: &mut Window, cx: &mut gpui_kit::App) {
        widgets::track_input(window, cx);
        widgets::track_focus_moves(window, cx);
    }

    /// What goes over the window's content: the notices, the dialogs, the tooltips, a listener for every press,
    /// wherever it lands (also on a dialog's overlay, which hides the view from the pointer), and while the keys don't
    /// reach the program its warning. `overlay`: the window is a panel's overlay.
    pub fn layers(
        &self,
        store: &Entity<Store>,
        overlay: bool,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Vec<AnyElement> {
        let lost = no_focus::lost(store.read(cx), window, cx);
        if self.border.get() != Some((lost, overlay)) {
            self.border.set(Some((lost, overlay)));
            no_focus::set_border(window, lost, overlay);
        }
        let tips = widgets::tip_layer(window, cx);
        let pointer = self.pointer.clone();
        let presses = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        pointer.set(true);
                        widgets::pointer_pressed(window, cx);
                    }
                })
            },
        )
        .absolute()
        .size_0();
        let notices = self.notices.clone().map(IntoElement::into_any_element);
        notices
            .into_iter()
            .chain([
                self.dialogs.clone().into_any_element(),
                tips.into_any_element(),
                presses.into_any_element(),
            ])
            .chain(lost.then(|| no_focus::layer(self.notices.is_some(), overlay, window)))
            .collect()
    }
}

/// Runs an action of the UI's own that needs no window.
pub fn run_own(store: &mut Store, action: ControlAction, cx: &mut Context<Store>) {
    use ControlAction as C;
    match action {
        C::JumpToTarget => {
            if let Some(cue) = store.target_cue() {
                commands::jump_to_target(store, cue, cx);
            }
        }
        C::ToggleArmed => commands::toggle_armed(store, cx),
        C::ToggleFlag => commands::press_flag(store, cx),
        C::FocusCommands => {
            store.focus_commands = true;
            if store.layout.placement(PanelId::Commands) == crate::layout::Placement::Hidden {
                store.change_layout(|layout| layout.toggle(PanelId::Commands), cx);
            }
            cx.emit(StoreEvent::FocusCommands);
        }
        panel => {
            if let Some(panel) = PanelId::ALL.into_iter().find(|id| id.toggle() == panel) {
                store.change_layout(|layout| layout.toggle(panel), cx);
            }
        }
    }
}

/// Releases the hotkey `cues` (fires their release trigger).
fn release(store: &Entity<Store>, cues: impl IntoIterator<Item = CueId>, cx: &gpui_kit::App) {
    let store = store.read(cx);
    for cue in cues {
        store.act(Action::ReleaseCue(cue));
    }
}
