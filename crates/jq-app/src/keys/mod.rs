//! The window's global keys: panic (Esc, fixed), the fixed keys of the cue list (arrows, Home, End and Ctrl+Up and Down
//! move the selection, Shift extends it, Ctrl+A selects all; Delete deletes while editing and stops the selected cues in show
//! mode), Ctrl+Left and Right, which close and open all groups, the fixed Ctrl shortcuts of edit mode (undo, redo,
//! copy, cut, paste, duplicate), the show's own (Ctrl+S saves, Ctrl+Shift+S saves as, Ctrl+N, Ctrl+O
//! and Ctrl+W create, open and close a show; also from a field, not N, O and W behind a dialog), Ctrl+F, which finds a
//! cue (behind a dialog it is the dialog's), Ctrl+comma, which opens the settings, and the actions bound in the
//! settings' key bindings (`settings.keys`: GO, FADE ALL, PAUSE ALL, STOP ALL, the actions on the selected cue, "Go
//! to", …). The main view takes them before the focused element sees them (capture phase), so a focused control never
//! also acts on them: a button reached with Tab does not click on Space as well, and GO does not depend on what has the
//! focus. Hotkeys come last (a key bound to an action is never a hotkey): a press starts every top-level cue and
//! soundboard button with that key, whichever page is open, and opens the page with it; the cues among them with a
//! release trigger are released when the key goes up (or the window loses the keys).
//!
//! Who keeps a key: a text field in edit mode keeps everything but Esc, Ctrl+F and the keys of the window itself (the
//! mode, full screen, the settings), if those type nothing; in show mode GO and panic win even over a text
//! field, which keeps its other keys (the one that finds a cue and a flag's note also those that type something).
//! Faders, sliders, toggle groups and tabs reached with Tab keep the keys that move them or the focus in them (arrows, Home,
//! End, …). Buttons and switches keep nothing, except a control of a dialog reached with Tab: in edit mode it keeps its
//! keys (Space clicks it), but not Esc. Behind an open dialog the cue list keeps still: its keys (arrows, Home, End,
//! Delete), the clipboard, undo and redo and "Go to" are left alone; GO, panic and the other transport keys still act.
//!
//! A binding names the physical key by its web name (`KeyboardEvent.code`), and is matched by it and the modifiers
//! held: the platform backends tell both (`gpui_kit::physical_key`, a patch of the vendored GPUI), so the numpad's keys
//! are not the top row's, Numpad Enter is not Enter and a German Z is `KeyY`. Where the key is not known (input
//! synthesized without one, tests) a chord matches by GPUI's name of the key, or a character key by the character it
//! had when it was recorded.

mod chord;
mod names;

use gpui_kit::{Keystroke, Modifiers, PhysicalKey, Window};
use jq_core::Action;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::{Chord, CueId, PageId, Show};

pub use chord::chord_of;
use chord::{is_function_key, matches};
pub use names::{action_name, bound_keys, key_parts, key_text, shortcut};

use crate::i18n::t;
use crate::layout::Mode;
use crate::selection::Move;

/// A key press or release as the keys see it: GPUI's keystroke and, where the platform tells it, the physical key
/// with every modifier held.
#[derive(Clone, Debug)]
pub struct Press {
    pub keystroke: Keystroke,
    pub physical: Option<PhysicalKey>,
}

impl Press {
    /// The key event being dispatched with `keystroke`.
    pub fn of(keystroke: &Keystroke) -> Self {
        Self { keystroke: keystroke.clone(), physical: gpui_kit::physical_key(keystroke) }
    }

    /// Ctrl (or Cmd), Shift and Alt as a binding stores them: with Shift also where it made the key's character, which
    /// GPUI's keystroke leaves out ("!" for Shift+1).
    fn modifiers(&self) -> Modifiers {
        self.physical.map_or(self.keystroke.modifiers, |physical| physical.modifiers)
    }

    /// The key, so its release can be told from others: its code, else GPUI's name.
    pub fn id(&self) -> String {
        self.physical.map_or_else(|| self.keystroke.key.clone(), |physical| physical.code.to_owned())
    }
}

/// What has the keyboard focus, as far as the global keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focused {
    /// Nothing that types: a button, a switch, the window itself.
    Control,
    /// A text field (gpui-component's `Input`, key context `Input`).
    TextField,
    /// A control of a dialog reached with Tab (not with the pointer).
    Tabbed,
}

impl Focused {
    /// From the key contexts on the focused element's path; `tabbed`: the focus is on a control of a dialog and was
    /// not placed by the pointer.
    pub fn of(window: &Window, tabbed: bool) -> Self {
        if window.context_stack().iter().any(|context| context.contains("Input")) {
            Focused::TextField
        } else if tabbed {
            Focused::Tabbed
        } else {
            Focused::Control
        }
    }
}

/// What the window does with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Sent once per press (a held key does not repeat it).
    Act(Action),
    /// Sent on every repeat of a held key too ([`repeating`]).
    Step(Action),
    /// An action on the selected cues ([`crate::store::Store::act_on_selected`]).
    Selected(ControlAction),
    /// The backup takes over from the primary.
    TakeOver,
    /// Moves the selection (or, following it, the playhead); `extend` moves the end of a range.
    Move(Move, bool),
    /// Moves the soundboard's selection by so many columns and rows.
    OnBoard(i8, i8),
    /// Deletes the selected cues (edit mode).
    Delete,
    /// Right (`true`) opens the selected group in the list, Left closes it, or the group around the selected cue.
    OpenGroup(bool),
    FocusGoto,
    /// Asks for a time to load or start the selected cue at.
    LoadAt(CueId),
    /// Opens every group in the list, or closes them all.
    OpenGroups(bool),
    /// Opens the field that finds a cue.
    Find,
    /// Another action of the UI's own ([`ControlAction::keys_only`]).
    Ui(ControlAction),
    /// The Menu key or Shift+F10: the cue list's context menu, at the selected cue.
    CueMenu,
    /// Ctrl+comma.
    OpenSettings,
    Copy,
    Cut,
    /// `linked` with Shift.
    Paste(bool),
    /// `linked` with Shift.
    Duplicate(bool),
    SelectAll,
    Undo,
    Redo,
    /// A key of the topmost dialog's player (the waveform dialog's preview).
    Player(PlayerKey),
    /// Ctrl+S.
    Save,
    /// Ctrl+Shift+S (nothing in show mode).
    SaveAs,
    /// Ctrl+N.
    NewShow,
    /// Ctrl+O.
    OpenShow,
    /// Starts the cues and opens the soundboard page whose hotkey this is ([`hotkeys`]).
    Hotkey,
    /// Ctrl+W.
    CloseShow,
    /// Taken and left without effect (Ctrl+N, Ctrl+O and Ctrl+W behind a dialog, which would stay open on another
    /// show).
    Nothing,
}

impl Key {
    /// Whether a held key does it again on every repeat.
    pub fn repeats(self) -> bool {
        match self {
            Key::Selected(action) => repeating(action),
            other => {
                matches!(other, Key::Step(_) | Key::Move(..) | Key::OnBoard(..) | Key::Undo | Key::Redo)
            }
        }
    }
}

/// What the waveform dialog's player does on a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerKey {
    /// Space: plays or stops.
    Play,
    /// I: the start to where it plays, or the cursor.
    Start,
    /// O: the end to there.
    End,
    /// M: a mark to jump to there.
    Mark,
    /// T: a trigger there.
    Trigger,
    /// S: splits the part there.
    Split,
    /// V: a vamp over the selected section or part.
    Vamp,
    /// Delete: removes what is selected (a part, vamp, mark or section).
    Remove,
    /// Ctrl+D: a copy of the selected part after it.
    Duplicate,
    /// Alt+Left: the selected part one place earlier.
    Earlier,
    /// Alt+Right: one place later.
    Later,
}

impl PlayerKey {
    /// Which of them the key named `key` is, with Ctrl (`ctrl`) or Alt (`alt`) held; Shift does not matter.
    fn of(key: &str, ctrl: bool, alt: bool) -> Option<Self> {
        match (key, ctrl, alt) {
            ("space", false, false) => Some(Self::Play),
            ("i", false, false) => Some(Self::Start),
            ("o", false, false) => Some(Self::End),
            ("m", false, false) => Some(Self::Mark),
            ("t", false, false) => Some(Self::Trigger),
            ("s", false, false) => Some(Self::Split),
            ("v", false, false) => Some(Self::Vamp),
            ("delete", false, false) => Some(Self::Remove),
            ("d", true, false) => Some(Self::Duplicate),
            ("left", false, true) => Some(Self::Earlier),
            ("right", false, true) => Some(Self::Later),
            _ => None,
        }
    }

    /// Whether it acts on what is selected, not on the player: it clicks nothing, so it works from a control reached
    /// with Tab too (the blocks of the parts and vamps).
    fn on_selection(self) -> bool {
        matches!(
            self,
            Self::Split | Self::Vamp | Self::Remove | Self::Duplicate | Self::Earlier | Self::Later
        )
    }

    /// The key as tooltips name it.
    pub fn name(self) -> String {
        match self {
            Self::Play => t!("key.space"),
            Self::Start => "I".into(),
            Self::End => "O".into(),
            Self::Mark => "M".into(),
            Self::Trigger => "T".into(),
            Self::Split => "S".into(),
            Self::Vamp => "V".into(),
            Self::Remove => t!("key.delete"),
            Self::Duplicate => format!("{}+D", t!("key.ctrl")),
            Self::Earlier => format!("{}+←", t!("key.alt")),
            Self::Later => format!("{}+→", t!("key.alt")),
        }
    }
}

/// What the keys depend on besides the key itself.
#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    pub mode: Mode,
    pub focused: Focused,
    pub keys: &'a [KeyBinding],
    /// Its cues, buttons and pages have the hotkeys the window takes.
    pub show: &'a Show,
    /// The selected cue (the inspector's), also the one a selected soundboard button starts.
    pub selected: Option<CueId>,
    /// Some cue (also only a marked one) or soundboard button is selected.
    pub has_selection: bool,
    /// The selection is on the soundboard: the arrows move it there.
    pub on_board: bool,
    /// The focus is in a field whose text is typed during a show: the one that finds a cue, or a flag's note.
    pub noting: bool,
    /// The focus is in the command line with nothing typed: Space there is no text, so it stays a key (GO).
    pub blank: bool,
    /// A dialog is open.
    pub in_dialog: bool,
    /// The topmost dialog steps through its draft with undo and redo.
    pub dialog_undo: bool,
    /// The topmost dialog has a player, which takes Space and the other [`PlayerKey`]s.
    pub player: bool,
}

/// The step actions, which repeat while their key is held: the playhead, the soundboard's page and the selected cue's
/// volume, pan and rate. Not the jumps within a cue: at the speed keys repeat they would be at its end, and start what
/// follows it, within a moment.
fn repeating(action: ControlAction) -> bool {
    use ControlAction as C;
    matches!(
        action,
        C::PlayheadNext
            | C::PlayheadPrev
            | C::SceneNext
            | C::ScenePrev
            | C::PageNext
            | C::PagePrev
            | C::VolumeUp
            | C::VolumeDown
            | C::PanLeft
            | C::PanRight
            | C::RateUp
            | C::RateDown
    )
}

/// Leaves Space and Esc to the window's keys (GO and panic) where gpui-component's menus and popovers bind them for
/// themselves (a focused menu would close on Esc, a Tab-focused menu trigger open on Space): key bindings are
/// matched before any key listener, so the window's capture listener would never see them. Esc then closes a menu
/// only when the settings say so (`EscapeMode::CloseFirst`, done by the window); Enter still opens a trigger. After
/// `gpui_kit::init`, whose bindings these outrank.
pub fn bind_overlay_keys(cx: &mut gpui_kit::App) {
    const LIBRARY_SEARCH: &str = "LibrarySearch > Input";
    const NUMBER_FIELD: &str = "NumberField > Input";
    const COMMAND_LINE: &str = "CommandLine > Input";
    fn free(key: &'static str, context: &'static str) -> gpui_kit::KeyBinding {
        gpui_kit::KeyBinding::new(key, gpui_kit::NoAction, Some(context))
    }
    cx.bind_keys([
        free("space", "Popover"),
        free("escape", "Popover"),
        free("escape", "PopoverContent"),
        free("escape", "PopupMenu"),
        // A recording key field takes these too (`widgets::key_capture`).
        free("tab", crate::widgets::KEY_CAPTURE),
        free("shift-tab", crate::widgets::KEY_CAPTURE),
        free("ctrl-c", crate::widgets::KEY_CAPTURE),
        free("cmd-c", crate::widgets::KEY_CAPTURE),
        // The library dialog's search field leaves Up and Down to the dialog, which moves through its list.
        free("up", LIBRARY_SEARCH),
        free("down", LIBRARY_SEARCH),
        // A number field steps with them (`widgets::NumberField`).
        free("up", NUMBER_FIELD),
        free("down", NUMBER_FIELD),
        // The command line moves through suggestions and earlier lines, and Tab takes a suggestion.
        free("up", COMMAND_LINE),
        free("down", COMMAND_LINE),
        free("tab", COMMAND_LINE),
    ]);
    // Tab leaves the rich-text editor rather than typing a tab.
    crate::widgets::rich_text_keys(cx);
}

/// What the window does with `press`, if it takes the key; `None` leaves it to the focused element. The fixed keys
/// go by GPUI's name of the key (the letter typed for the Ctrl shortcuts), the bound ones and hotkeys by their chord.
pub fn global_key(press: &Press, now: &Situation) -> Option<Key> {
    let keystroke = &press.keystroke;
    let modifiers = &keystroke.modifiers;
    let ctrl = modifiers.control || modifiers.platform;
    // Esc always panics, also with Shift, and no field keeps it.
    if keystroke.key == "escape" && !(ctrl || modifiers.alt) {
        return Some(Key::Act(Action::Panic));
    }
    // The show's own keys, from a field too (its text is sent first); not with AltGr (Ctrl+Alt), which types.
    if ctrl && !modifiers.alt {
        match keystroke.key.as_str() {
            "s" => return Some(if modifiers.shift { Key::SaveAs } else { Key::Save }),
            "n" | "o" | "w" if !modifiers.shift => {
                return Some(match keystroke.key.as_str() {
                    _ if now.in_dialog => Key::Nothing,
                    "n" => Key::NewShow,
                    "w" => Key::CloseShow,
                    _ => Key::OpenShow,
                });
            }
            _ => {}
        }
    }
    if ctrl && !modifiers.alt && !modifiers.shift && !now.in_dialog {
        match keystroke.key.as_str() {
            "f" => return Some(Key::Find),
            "," => return Some(Key::OpenSettings),
            _ => {}
        }
    }
    let bound = now.keys.iter().find(|binding| matches(&binding.chord, press)).map(|binding| binding.action);
    // The window's own, from a field too where the key types nothing.
    let types_nothing = (ctrl && !modifiers.alt) || is_function_key(&keystroke.key.to_uppercase());
    match bound {
        Some(ControlAction::FullScreen) if types_nothing => return Some(Key::Ui(ControlAction::FullScreen)),
        Some(ControlAction::ToggleMode) if types_nothing && !now.in_dialog => {
            return Some(Key::Ui(ControlAction::ToggleMode));
        }
        _ => {}
    }
    let typing = now.focused == Focused::TextField;
    let editing = now.mode == Mode::Edit;
    if editing && typing {
        return None;
    }
    // The waveform dialog's keys for its parts with Ctrl or Alt (not AltGr, Ctrl+Alt, which types).
    if now.player
        && editing
        && (ctrl != modifiers.alt)
        && let Some(key) = PlayerKey::of(&keystroke.key, ctrl, modifiers.alt)
    {
        return Some(Key::Player(key));
    }
    // The fixed Ctrl shortcuts of edit mode, by the letter typed; behind a dialog they act on nothing, but undo and
    // redo go to a dialog that claims them.
    if editing && ctrl && !modifiers.alt {
        let shift = modifiers.shift;
        if now.in_dialog && matches!(keystroke.key.as_str(), "z" | "y" | "c" | "x" | "v" | "d") {
            let undo = match keystroke.key.as_str() {
                "z" => Some(if shift { Key::Redo } else { Key::Undo }),
                "y" => Some(Key::Redo),
                _ => None,
            };
            return undo.filter(|_| now.dialog_undo);
        }
        let key = match keystroke.key.as_str() {
            "z" => Some(if shift { Key::Redo } else { Key::Undo }),
            "y" => Some(Key::Redo),
            "c" | "x" if now.has_selection => Some(if keystroke.key == "c" { Key::Copy } else { Key::Cut }),
            "d" => now.has_selection.then_some(Key::Duplicate(shift)),
            "v" => Some(Key::Paste(shift)),
            _ => None,
        };
        if key.is_some() {
            return key;
        }
    }
    // Selects in show mode too.
    if ctrl && !modifiers.alt && !typing && !now.in_dialog && keystroke.key == "a" {
        return Some(Key::SelectAll);
    }
    // In show mode GO and panic win even over a focused field, but for what is typed into the one that finds a cue or a
    // flag's note.
    let types = !types_nothing && (keystroke.key == "space" || keystroke.key.chars().count() == 1);
    let wins = !editing
        && matches!(bound, Some(ControlAction::Go | ControlAction::Panic))
        && !(typing && now.noting && types && !(now.blank && keystroke.key == "space"));
    if typing && !wins {
        return None;
    }
    // The waveform dialog's player takes Space, but not from a control reached with Tab while editing, which clicks
    // with it; and the keys that set its times, while editing.
    if now.player
        && !ctrl
        && !modifiers.alt
        && !wins
        && let Some(key) = PlayerKey::of(&keystroke.key, false, false)
        && (editing || key == PlayerKey::Play)
    {
        return (!(editing && now.focused == Focused::Tabbed) || key.on_selection())
            .then_some(Key::Player(key));
    }
    if now.focused == Focused::Tabbed && !wins && bound != Some(ControlAction::Panic) {
        return None;
    }
    let plain = !ctrl && !modifiers.alt;
    let extend = modifiers.shift;
    let list_move = match keystroke.key.as_str() {
        "down" => Some(Move::By(1)),
        "up" => Some(Move::By(-1)),
        "home" => Some(Move::Start),
        "end" => Some(Move::End),
        _ => None,
    };
    let ctrl_move =
        ctrl && !modifiers.alt && matches!(keystroke.key.as_str(), "up" | "down" | "left" | "right");
    if now.in_dialog && ((plain && list_move.is_some()) || ctrl_move || keystroke.key == "delete") {
        return None;
    }
    if plain && now.on_board && editing && !now.in_dialog {
        match keystroke.key.as_str() {
            "left" => return Some(Key::OnBoard(-1, 0)),
            "right" => return Some(Key::OnBoard(1, 0)),
            "up" => return Some(Key::OnBoard(0, -1)),
            "down" => return Some(Key::OnBoard(0, 1)),
            _ => {}
        }
    }
    if plain && let Some(to) = list_move {
        return Some(Key::Move(to, extend));
    }
    if ctrl && !modifiers.alt {
        match keystroke.key.as_str() {
            "up" => return Some(Key::Move(Move::PrevScene, extend)),
            "down" => return Some(Key::Move(Move::NextScene, extend)),
            "left" | "right" if !modifiers.shift => return Some(Key::OpenGroups(keystroke.key == "right")),
            _ => {}
        }
    }
    if plain && !modifiers.shift && keystroke.key == "delete" {
        return if editing {
            now.has_selection.then_some(Key::Delete)
        } else {
            now.selected.map(|_| Key::Selected(ControlAction::StopCue))
        };
    }
    // The context menu's fixed keys (`jq_core::keys::fixed_keys`): the Menu key, also with Shift, and Shift+F10.
    if plain && (keystroke.key == "menu" || (modifiers.shift && keystroke.key == "f10")) {
        return (!now.in_dialog).then_some(Key::CueMenu);
    }
    // Left and Right open and close groups in the list (fixed keys, as Up and Down are).
    if plain && !modifiers.shift && matches!(keystroke.key.as_str(), "left" | "right") {
        if now.on_board || now.in_dialog {
            return None;
        }
        return now.selected.map(|_| Key::OpenGroup(keystroke.key == "right"));
    }
    // Hotkeys come last.
    let Some(bound) = bound else {
        return (!hotkeys(now.show, press).is_empty()).then_some(Key::Hotkey);
    };
    if bound == ControlAction::FocusGoto {
        return (!now.in_dialog).then_some(Key::FocusGoto);
    }
    if bound == ControlAction::LoadAtCue {
        // As its menu entry: only a cue of the main list can be loaded.
        let loadable = |cue: &CueId| !now.in_dialog && now.show.index_of(*cue).is_some();
        return now.selected.filter(loadable).map(Key::LoadAt);
    }
    if bound.keys_only() {
        use ControlAction as C;
        let possible = match bound {
            C::ToggleArmed => editing && now.has_selection,
            C::ToggleFlag => now.has_selection,
            C::JumpToTarget => now.selected.is_some(),
            _ => true,
        };
        return ((possible && !now.in_dialog) || bound == C::FullScreen).then_some(Key::Ui(bound));
    }
    if bound == ControlAction::TakeOver {
        return Some(Key::TakeOver);
    }
    let Some(action) = bound.action(None) else {
        // An action on the selected cues: nothing without one.
        return now.selected.map(|_| Key::Selected(bound));
    };
    Some(if repeating(bound) { Key::Step(action) } else { Key::Act(action) })
}

/// What a hotkey does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hotkeys {
    /// The actions of the soundboard's buttons with it. They come before the cues: a key that fades everything out and
    /// starts a cue leaves that cue playing.
    pub actions: Vec<Action>,
    /// The cues it starts: the list's with that key and those of the soundboard's buttons with it, whichever page is
    /// open. Each with whether it is released when the key goes up.
    pub cues: Vec<(CueId, bool)>,
    /// The soundboard page it opens.
    pub page: Option<PageId>,
}

impl Hotkeys {
    fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.cues.is_empty() && self.page.is_none()
    }
}

/// What `press` is the hotkey of; a key several cues have starts them all, one cue only once.
pub fn hotkeys(show: &Show, press: &Press) -> Hotkeys {
    let pressed = |hotkey: Option<&Chord>| hotkey.is_some_and(|hotkey| matches(hotkey, press));
    let (buttons, cues) = show.triggered(|trigger| pressed(trigger.hotkey));
    let actions = buttons.into_iter().map(|button| button.action.into()).collect();
    let releases = |id| show.cue(id).is_some_and(|cue| cue.release_trigger);
    let cues = cues.into_iter().map(|id| (id, releases(id))).collect();
    let page = show.soundboard.iter().find(|page| pressed(page.hotkey.as_ref())).map(|page| page.id);
    Hotkeys { actions, cues, page }
}

/// Whether `press` is set to GO or panic in `keys`: what else takes the key must leave it to them.
pub fn plays(keys: &[KeyBinding], press: &Press) -> bool {
    keys.iter().any(|binding| {
        matches!(binding.action, ControlAction::Go | ControlAction::Panic) && matches(&binding.chord, press)
    })
}

#[cfg(test)]
mod tests;
