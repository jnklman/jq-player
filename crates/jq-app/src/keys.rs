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
//! Buttons, switches and toggles keep nothing, except a control of a dialog reached with Tab: in edit mode it keeps its
//! keys (Space clicks it), but not Esc. Behind an open dialog the cue list keeps still: its keys (arrows, Home, End,
//! Delete), the clipboard, undo and redo and "Go to" are left alone; GO, panic and the other transport keys still act.
//!
//! A binding names the physical key by its web name (`KeyboardEvent.code`), and is matched by it and the modifiers
//! held: the platform backends tell both (`gpui_kit::physical_key`, a patch of the vendored GPUI), so the numpad's keys
//! are not the top row's, Numpad Enter is not Enter and a German Z is `KeyY`. Where the key is not known (input
//! synthesized without one, tests) a chord matches by GPUI's name of the key, or a character key by the character it
//! had when it was recorded.

use gpui_kit::{Keystroke, Modifiers, PhysicalKey, Window};
use jq_core::Action;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::{Chord, CueId, PageId, Show};

use crate::i18n::t;
use crate::layout::Mode;
use crate::panels::PanelId;
use crate::selection::Move;
use crate::store::Store;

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
    /// An action on the selected cues ([`Store::act_on_selected`]).
    Selected(ControlAction),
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
    /// M: a mark there.
    Mark,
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

/// Whether `press` is the chord: the same key, Ctrl (or Cmd), Shift and Alt alike.
fn matches(chord: &Chord, press: &Press) -> bool {
    let modifiers = press.modifiers();
    if chord.ctrl != (modifiers.control || modifiers.platform)
        || chord.shift != modifiers.shift
        || chord.alt != modifiers.alt
    {
        return false;
    }
    if let Some(physical) = press.physical {
        return chord.code == physical.code;
    }
    match key_name(&chord.code) {
        Some(name) => press.keystroke.key == name,
        None => character(chord).is_some_and(|character| press.keystroke.key == character.to_lowercase()),
    }
}

/// Without the physical key: GPUI's name of the key a chord's code names; `None` for one matched by its character
/// or not known.
fn key_name(code: &str) -> Option<String> {
    let name = match code {
        "Space" => "space",
        "Escape" => "escape",
        "Enter" | "NumpadEnter" => "enter",
        "Tab" => "tab",
        "Backspace" => "backspace",
        "Delete" => "delete",
        "Insert" => "insert",
        "Home" => "home",
        "End" => "end",
        "PageUp" => "pageup",
        "PageDown" => "pagedown",
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        "Pause" => "pause",
        "ScrollLock" => "scrolllock",
        _ if is_function_key(code) => return Some(code.to_lowercase()),
        _ => return None,
    };
    Some(name.to_owned())
}

/// F1 … F24.
fn is_function_key(code: &str) -> bool {
    code.strip_prefix('F')
        .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// Without the physical key: the character a character key had when it was recorded; else the one its code names on
/// a US layout ("KeyF", "Digit1").
fn character(chord: &Chord) -> Option<String> {
    let label = chord.label.trim();
    if label.chars().count() == 1 {
        return Some(label.to_owned());
    }
    let code = chord.code.as_str();
    code.strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        .filter(|rest| rest.chars().count() == 1)
        .map(str::to_owned)
}

/// The chord of a key press: the key's code with Ctrl (or Cmd), Shift and Alt, and what it types (or, for a key that
/// types nothing, its code) as the label; `None` for a key it cannot name.
pub fn chord_of(press: &Press) -> Option<Chord> {
    let keystroke = &press.keystroke;
    let code = match press.physical {
        Some(physical) => physical.code.to_owned(),
        None => code_of_name(&keystroke.key).or_else(|| single(&keystroke.key).map(code_of_character))?,
    };
    let label = if code == "Space" {
        " ".to_owned()
    } else if let Some(typed) = keystroke.key_char.as_deref().filter(|typed| single(typed).is_some()) {
        typed.to_owned()
    } else if single(&keystroke.key).is_some() {
        keystroke.key.clone()
    } else {
        code.clone()
    };
    let modifiers = press.modifiers();
    Some(Chord {
        code,
        ctrl: modifiers.control || modifiers.platform,
        shift: modifiers.shift,
        alt: modifiers.alt,
        label,
    })
}

/// The one character of `text`, if it is one that can be seen.
fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|c| chars.next().is_none() && !c.is_control())
}

/// Without the physical key: the code of a key GPUI names (the inverse of [`key_name`]); `None` for a character key.
fn code_of_name(name: &str) -> Option<String> {
    let code = match name {
        "space" => "Space",
        "escape" => "Escape",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "pause" => "Pause",
        "scrolllock" => "ScrollLock",
        _ => {
            let upper = name.to_uppercase();
            return is_function_key(&upper).then_some(upper);
        }
    };
    Some(code.to_owned())
}

/// Without the physical key: the code of the key that types `character` on a US keyboard; a character that has none
/// there (`ü`) is its own code, which no other key has.
fn code_of_character(character: char) -> String {
    let lower = character.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        return format!("Key{}", lower.to_ascii_uppercase());
    }
    if lower.is_ascii_digit() {
        return format!("Digit{lower}");
    }
    let code = match lower {
        '`' => "Backquote",
        '-' => "Minus",
        '=' => "Equal",
        '[' => "BracketLeft",
        ']' => "BracketRight",
        '\\' => "Backslash",
        ';' => "Semicolon",
        '\'' => "Quote",
        ',' => "Comma",
        '.' => "Period",
        '/' => "Slash",
        _ => return character.to_uppercase().collect(),
    };
    code.to_owned()
}

/// The keys of the chord: "Strg", "Umschalt", "F5".
pub fn key_parts(chord: &Chord) -> Vec<String> {
    let mut parts = Vec::new();
    if chord.ctrl {
        parts.push(t!("key.ctrl"));
    }
    if chord.alt {
        parts.push(t!("key.alt"));
    }
    if chord.shift {
        parts.push(t!("key.shift"));
    }
    parts.push(key_label(chord));
    parts
}

/// The key alone, as printed on it: "F5", "Num 1", "Leertaste", "Ü".
pub fn key_label(chord: &Chord) -> String {
    let code = chord.code.as_str();
    let named = match code {
        "Space" => t!("key.space"),
        "Escape" => t!("key.escape"),
        "Enter" => t!("key.enter"),
        "Tab" => t!("key.tab"),
        "Backspace" => t!("key.backspace"),
        "Delete" => t!("key.delete"),
        "Insert" => t!("key.insert"),
        "Home" => t!("key.home"),
        "End" => t!("key.end"),
        "PageUp" => t!("key.page_up"),
        "PageDown" => t!("key.page_down"),
        "ArrowUp" => t!("key.arrow_up"),
        "ArrowDown" => t!("key.arrow_down"),
        "ArrowLeft" => t!("key.arrow_left"),
        "ArrowRight" => t!("key.arrow_right"),
        "Pause" => t!("key.pause"),
        "PrintScreen" => t!("key.print_screen"),
        "ScrollLock" => t!("key.scroll_lock"),
        "ContextMenu" => t!("key.context_menu"),
        "NumpadAdd" => t!("key.numpad_add"),
        "NumpadSubtract" => t!("key.numpad_subtract"),
        "NumpadMultiply" => t!("key.numpad_multiply"),
        "NumpadDivide" => t!("key.numpad_divide"),
        "NumpadDecimal" => t!("key.numpad_decimal"),
        "NumpadEnter" => t!("key.numpad_enter"),
        "NumpadEqual" => t!("key.numpad_equal"),
        _ => String::new(),
    };
    if !named.is_empty() {
        return named;
    }
    if is_function_key(code) {
        return code.to_owned();
    }
    if let Some(digit) = code.strip_prefix("Numpad").filter(|rest| rest.len() == 1) {
        return format!("Num {digit}");
    }
    // What the key types on the layout in use, else what it typed when it was recorded.
    if let Some(typed) = crate::key_labels::label(code) {
        return typed.to_uppercase();
    }
    let label = &chord.label;
    if !label.trim().is_empty() && label.chars().count() == 1 {
        return label.to_uppercase();
    }
    code.trim_start_matches("Key").trim_start_matches("Digit").to_owned()
}

/// The whole chord: "Strg + Umschalt + F5".
pub fn key_text(chord: &Chord) -> String {
    key_parts(chord).join(" + ")
}

/// A global action's name.
pub fn action_name(action: ControlAction) -> String {
    use ControlAction as C;
    match action {
        C::Go => t!("action.go"),
        C::StopAll => t!("action.stop_all"),
        C::Panic => t!("action.panic"),
        C::Oops => t!("action.oops"),
        C::ResetShow => t!("action.reset_show"),
        C::FadeAll => t!("action.fade_all"),
        C::PauseAll => t!("action.pause_all"),
        C::ResumeAll => t!("action.resume_all"),
        C::TogglePauseAll => t!("action.toggle_pause_all"),
        C::PlayheadNext => t!("action.playhead_next"),
        C::PlayheadPrev => t!("action.playhead_prev"),
        C::SceneNext => t!("action.scene_next"),
        C::ScenePrev => t!("action.scene_prev"),
        C::PlayheadToRunning => t!("action.playhead_to_running"),
        C::PlayheadToSelected => t!("action.playhead_to_selected"),
        C::PageNext => t!("action.page_next"),
        C::PagePrev => t!("action.page_prev"),
        C::StopPreview => t!("action.stop_preview"),
        C::Preview => t!("action.preview"),
        C::TogglePauseCue => t!("action.toggle_pause_cue"),
        C::StopCue => t!("action.stop_cue"),
        C::FadeCue => t!("action.fade_cue"),
        C::RestartCue => t!("action.restart_cue"),
        C::ExitLoopCue => t!("action.exit_loop_cue"),
        C::NextItem => t!("action.next_item"),
        C::KeepCue => t!("action.keep_cue"),
        C::CancelFollowCue => t!("action.cancel_follow_cue"),
        C::JumpBack => t!("action.jump_back"),
        C::JumpForward => t!("action.jump_forward"),
        C::JumpEnd => t!("action.jump_end"),
        C::VolumeUp => t!("action.volume_up"),
        C::VolumeDown => t!("action.volume_down"),
        C::PanLeft => t!("action.pan_left"),
        C::PanRight => t!("action.pan_right"),
        C::RateUp => t!("action.rate_up"),
        C::RateDown => t!("action.rate_down"),
        C::FocusGoto => t!("action.focus_goto"),
        C::LoadAtCue => t!("action.load_at_cue"),
        C::JumpToTarget => t!("action.jump_to_target"),
        C::ToggleArmed => t!("action.toggle_armed"),
        C::ToggleFlag => t!("action.toggle_flag"),
        C::ToggleMode => t!("action.toggle_mode"),
        C::FullScreen => t!("layout.full_screen"),
        C::FocusCommands => t!("action.focus_commands"),
        C::ToggleTransport
        | C::ToggleCues
        | C::ToggleActive
        | C::ToggleInspector
        | C::TogglePlayhead
        | C::ToggleStopwatches
        | C::ToggleSoundboard
        | C::ToggleMixer
        | C::ToggleCommands => {
            let panel = PanelId::ALL.into_iter().find(|panel| panel.toggle() == action);
            t!("action.toggle_panel", panel = panel.map_or_else(String::new, PanelId::title))
        }
    }
}

/// The keys bound to `action` on this machine, as menu items and tooltips name them; empty if none are.
pub fn shortcut(store: &Store, action: ControlAction) -> String {
    store.show.as_ref().map_or_else(String::new, |show| bound_keys(&show.view.settings.keys, &[action]))
}

/// The keys bound to the first of `actions` that has any, "Leertaste / F1"; empty if none has. Panic always has Esc.
pub fn bound_keys(keys: &[KeyBinding], actions: &[ControlAction]) -> String {
    for &action in actions {
        let mut own: Vec<String> = keys
            .iter()
            .filter(|binding| binding.action == action)
            .map(|binding| key_text(&binding.chord))
            .collect();
        if action == ControlAction::Panic {
            own.insert(0, t!("key.escape"));
        }
        if !own.is_empty() {
            return own.join(" / ");
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use jq_core::keys::default_keys;
    use jq_show::{BoardButton, BoardPage, Cell, Cue, CueKind, WaitCue};

    use super::*;

    static NO_SHOW: std::sync::LazyLock<Show> = std::sync::LazyLock::new(Show::default);

    fn situation<'a>(mode: Mode, focused: Focused, keys: &'a [KeyBinding]) -> Situation<'a> {
        Situation {
            mode,
            focused,
            keys,
            show: &NO_SHOW,
            selected: None,
            has_selection: false,
            on_board: false,
            noting: false,
            blank: false,
            in_dialog: false,
            dialog_undo: false,
            player: false,
        }
    }

    fn key(key: &'static str, mode: Mode, focused: Focused) -> Option<Key> {
        global_key(&press(key), &situation(mode, focused, &default_keys()))
    }

    fn action(name: &'static str, mode: Mode, focused: Focused) -> Option<Action> {
        match key(name, mode, focused) {
            Some(Key::Act(action)) => Some(action),
            _ => None,
        }
    }

    /// A press whose physical key is not known: matched by GPUI's name.
    fn press(name: &'static str) -> Press {
        Press { keystroke: Keystroke::parse(name).unwrap(), physical: None }
    }

    fn bind(chord: Chord, action: ControlAction) -> KeyBinding {
        KeyBinding { chord, action }
    }

    /// A held key goes on doing the same on the remote page.
    #[test]
    fn the_page_repeats_the_same_actions() {
        let page = include_str!("../../../remote/src/keys.ts");
        let actions = |list: &str| -> Vec<ControlAction> {
            let (_, after) = page.split_once(list).unwrap();
            let (names, _) = after.split_once(']').unwrap();
            let names = names.split('\'').skip(1).step_by(2);
            names.map(|name| serde_json::from_value(name.into()).unwrap()).collect()
        };
        let mut repeated = actions("REMOTE_ACTIONS = [");
        repeated.retain(|action| repeating(*action));
        assert_eq!(actions("REPEATING: readonly RemoteAction[] = ["), repeated);
    }

    #[test]
    fn the_shows_own_keys_work_from_fields_and_not_behind_dialogs() {
        assert_eq!(key("ctrl-s", Mode::Edit, Focused::TextField), Some(Key::Save));
        assert_eq!(key("ctrl-s", Mode::Show, Focused::Control), Some(Key::Save));
        assert_eq!(key("ctrl-shift-s", Mode::Edit, Focused::Control), Some(Key::SaveAs));
        assert_eq!(key("ctrl-n", Mode::Edit, Focused::TextField), Some(Key::NewShow));
        assert_eq!(key("ctrl-o", Mode::Show, Focused::Control), Some(Key::OpenShow));
        assert_eq!(key("ctrl-w", Mode::Edit, Focused::TextField), Some(Key::CloseShow));
        assert_eq!(key("ctrl-w", Mode::Show, Focused::Control), Some(Key::CloseShow));
        assert_eq!(key("ctrl-alt-s", Mode::Edit, Focused::TextField), None, "AltGr types");
        assert_eq!(key("ctrl-f", Mode::Edit, Focused::TextField), Some(Key::Find));
        let mut in_dialog = situation(Mode::Edit, Focused::Control, &[]);
        in_dialog.in_dialog = true;
        let take = |name| global_key(&press(name), &in_dialog);
        assert_eq!(take("ctrl-f"), None, "the settings' search");
        assert_eq!(take("ctrl-o"), Some(Key::Nothing));
        assert_eq!(take("ctrl-n"), Some(Key::Nothing));
        assert_eq!(take("ctrl-w"), Some(Key::Nothing));
        assert_eq!(take("ctrl-s"), Some(Key::Save));
    }

    #[test]
    fn go_panic_and_the_list_keys() {
        assert_eq!(action("space", Mode::Edit, Focused::Control), Some(Action::Go));
        assert_eq!(action("escape", Mode::Edit, Focused::Control), Some(Action::Panic));
        assert_eq!(action("shift-escape", Mode::Show, Focused::Control), Some(Action::Panic));
        assert_eq!(key("down", Mode::Show, Focused::Control), Some(Key::Move(Move::By(1), false)));
        assert_eq!(key("shift-up", Mode::Edit, Focused::Control), Some(Key::Move(Move::By(-1), true)));
        assert_eq!(key("shift-up", Mode::Show, Focused::Control), Some(Key::Move(Move::By(-1), true)));
        assert_eq!(key("home", Mode::Show, Focused::Control), Some(Key::Move(Move::Start, false)));
        assert_eq!(key("ctrl-down", Mode::Show, Focused::Control), Some(Key::Move(Move::NextScene, false)));
        assert_eq!(key("ctrl-space", Mode::Show, Focused::Control), None);
        assert_eq!(key("enter", Mode::Show, Focused::Control), None);
    }

    /// Left and Right open and close the selected group, unless a key binding has them; nothing without a selection.
    #[test]
    fn left_and_right_open_and_close_groups() {
        let mut now = situation(Mode::Show, Focused::Control, &[]);
        assert_eq!(global_key(&press("right"), &now), None, "nothing selected");
        now.selected = Some(CueId::new());
        assert_eq!(global_key(&press("right"), &now), Some(Key::OpenGroup(true)));
        assert_eq!(global_key(&press("left"), &now), Some(Key::OpenGroup(false)));
        let keys = [bind(Chord::new("ArrowLeft", ""), ControlAction::StopAll)];
        now.keys = &keys;
        assert_eq!(global_key(&press("left"), &now), Some(Key::OpenGroup(false)), "a fixed key, never bound");
    }

    #[test]
    fn the_bound_transport_keys() {
        assert_eq!(action("f", Mode::Show, Focused::Control), Some(Action::FadeAll));
        assert_eq!(action("pause", Mode::Show, Focused::Control), Some(Action::TogglePauseAll));
        assert_eq!(action("shift-f", Mode::Show, Focused::Control), None);
        let keys = [
            bind(Chord::new("F12", ""), ControlAction::StopAll),
            bind(Chord::new("KeyP", "p").ctrl().shift(), ControlAction::PauseAll),
            bind(Chord::new("Digit1", "1"), ControlAction::ResumeAll),
        ];
        let take = |name| global_key(&press(name), &situation(Mode::Show, Focused::Control, &keys));
        assert_eq!(take("f12"), Some(Key::Act(Action::StopAll)));
        assert_eq!(take("ctrl-shift-p"), Some(Key::Act(Action::PauseAll)));
        assert_eq!(take("1"), Some(Key::Act(Action::ResumeAll)));
        assert_eq!(take("space"), None, "GO only where it is bound");
    }

    #[test]
    fn actions_on_the_selected_cue() {
        let mut keys = default_keys();
        keys.push(bind(Chord::new("KeyV", "v"), ControlAction::VolumeUp));
        let cue = CueId::new();
        let take = |name, selected| {
            let now = Situation {
                selected,
                has_selection: selected.is_some(),
                ..situation(Mode::Show, Focused::Control, &keys)
            };
            global_key(&press(name), &now)
        };
        assert_eq!(take("k", None), None, "nothing to act on");
        assert_eq!(take("k", Some(cue)), Some(Key::Selected(ControlAction::TogglePauseCue)));
        assert_eq!(take("v", Some(cue)), Some(Key::Selected(ControlAction::VolumeUp)));
        assert_eq!(take("delete", Some(cue)), Some(Key::Selected(ControlAction::StopCue)));
        assert_eq!(take("ctrl-g", None), Some(Key::FocusGoto));
        // A load at a time only for a cue of the main list, not for one that is elsewhere.
        let listed = jq_show::Cue::new(jq_show::CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        let id = listed.id;
        let show = Show { cues: vec![listed], ..Show::default() };
        let keys = [bind(Chord::new("F5", ""), ControlAction::LoadAtCue)];
        let load = |selected| {
            let now = Situation { selected, show: &show, ..situation(Mode::Show, Focused::Control, &keys) };
            global_key(&press("f5"), &now)
        };
        assert_eq!((load(Some(id)), load(Some(cue)), load(None)), (Some(Key::LoadAt(id)), None, None));
        assert_eq!(take("menu", Some(cue)), Some(Key::CueMenu));
    }

    /// A held key goes on stepping (playhead, scenes, soundboard pages, levels, undo), but starts, stops and jumps once.
    #[test]
    fn held_keys_repeat_only_steps() {
        use ControlAction as C;
        let cue = CueId::new();
        let repeats = |action| {
            let keys = [bind(Chord::new("F5", ""), action)];
            let now = Situation { selected: Some(cue), ..situation(Mode::Show, Focused::Control, &keys) };
            global_key(&press("f5"), &now).unwrap().repeats()
        };
        for action in [
            C::PlayheadNext,
            C::PlayheadPrev,
            C::SceneNext,
            C::ScenePrev,
            C::PageNext,
            C::PagePrev,
            C::VolumeUp,
        ] {
            assert!(repeats(action), "{action:?}");
        }
        for action in [C::Go, C::Panic, C::Oops, C::StopCue, C::NextItem, C::JumpForward, C::TogglePauseAll] {
            assert!(!repeats(action), "{action:?}");
        }
        assert!(Key::Undo.repeats() && Key::Redo.repeats() && Key::Move(Move::By(1), false).repeats());
        assert!(!Key::Delete.repeats() && !Key::Paste(false).repeats() && !Key::Duplicate(false).repeats());
    }

    /// In show mode Space is typed into the field that finds a cue and a flag's note; a GO key that types nothing still
    /// GOes, and so does Space on the field's buttons or in another field.
    #[test]
    fn space_is_typed_into_the_find_and_note_fields() {
        let mut keys = default_keys();
        keys.push(bind(Chord::new("F5", ""), ControlAction::Go));
        let take = |name, focused, noting| {
            global_key(&press(name), &Situation { noting, ..situation(Mode::Show, focused, &keys) })
        };
        let go = Some(Key::Act(Action::Go));
        assert_eq!(take("space", Focused::TextField, true), None);
        assert_eq!(take("f5", Focused::TextField, true), go);
        assert_eq!(take("escape", Focused::TextField, true), Some(Key::Act(Action::Panic)));
        assert_eq!(take("space", Focused::Control, true), go);
        assert_eq!(take("space", Focused::TextField, false), go);
        // The command line with nothing typed: Space GOes, a GO on a letter is typed.
        keys.push(bind(Chord::new("KeyG", "g"), ControlAction::Go));
        let blank = |name, mode| {
            let now = Situation { noting: true, blank: true, ..situation(mode, Focused::TextField, &keys) };
            global_key(&press(name), &now)
        };
        assert_eq!(blank("space", Mode::Show), go);
        assert_eq!(blank("g", Mode::Show), None);
        assert_eq!(blank("space", Mode::Edit), None);
    }

    /// Ctrl+D duplicates while editing, Ctrl+Left and Right close and open all groups, Ctrl+comma opens the settings
    /// (from a field too); none of them behind a dialog.
    #[test]
    fn the_fixed_ctrl_keys_of_the_list_and_the_settings() {
        let keys = default_keys();
        let take = |name, mode, focused, has_selection, in_dialog| {
            let now = Situation { has_selection, in_dialog, ..situation(mode, focused, &keys) };
            global_key(&press(name), &now)
        };
        let (control, field) = (Focused::Control, Focused::TextField);
        assert_eq!(take("ctrl-d", Mode::Edit, control, true, false), Some(Key::Duplicate(false)));
        assert_eq!(take("ctrl-shift-d", Mode::Edit, control, true, false), Some(Key::Duplicate(true)));
        assert_eq!(take("ctrl-shift-d", Mode::Edit, control, true, true), None);
        assert_eq!(take("ctrl-shift-d", Mode::Show, control, true, false), None);
        assert_eq!(take("ctrl-d", Mode::Edit, control, false, false), None);
        assert_eq!(take("ctrl-d", Mode::Edit, field, true, false), None);
        assert_eq!(take("ctrl-d", Mode::Show, control, true, false), None);
        for mode in [Mode::Edit, Mode::Show] {
            assert_eq!(take("ctrl-right", mode, control, false, false), Some(Key::OpenGroups(true)));
            assert_eq!(take("ctrl-left", mode, control, false, false), Some(Key::OpenGroups(false)));
            assert_eq!(take("ctrl-left", mode, field, false, false), None, "moves by words");
            assert_eq!(take("ctrl-,", mode, field, false, false), Some(Key::OpenSettings));
        }
        for name in ["ctrl-d", "ctrl-right", "ctrl-left", "ctrl-,"] {
            assert_eq!(take(name, Mode::Edit, control, true, true), None, "{name}");
        }
    }

    /// The UI's own actions: arming only while editing, flagging in both modes, each with a selection; none but full
    /// screen behind a dialog, and only the window's from a text field, where the key types nothing.
    #[test]
    fn the_uis_own_actions() {
        use ControlAction as C;
        let mut keys = default_keys();
        let take = |keys: &[KeyBinding], name, mode, focused, selected: bool, in_dialog| {
            let now = Situation {
                selected: selected.then(CueId::new),
                has_selection: selected,
                in_dialog,
                ..situation(mode, focused, keys)
            };
            match global_key(&press(name), &now) {
                Some(Key::Ui(action)) => Some(action),
                _ => None,
            }
        };
        let (edit, show) = (Mode::Edit, Mode::Show);
        let (control, field) = (Focused::Control, Focused::TextField);
        assert_eq!(take(&keys, "d", edit, control, true, false), Some(C::ToggleArmed));
        assert_eq!(take(&keys, "d", edit, control, false, false), None);
        assert_eq!(take(&keys, "d", edit, field, true, false), None, "typed");
        assert_eq!(take(&keys, "d", show, control, true, false), None);
        for mode in [edit, show] {
            assert_eq!(take(&keys, "ctrl-m", mode, control, true, false), Some(C::ToggleFlag));
            assert_eq!(take(&keys, "ctrl-m", mode, control, false, false), None);
        }
        assert_eq!(take(&keys, "ctrl-j", show, control, true, false), Some(C::JumpToTarget));
        assert_eq!(take(&keys, "ctrl-i", edit, control, false, false), Some(C::ToggleInspector));
        assert_eq!(take(&keys, "ctrl-i", edit, field, false, false), None, "italic");
        for focused in [control, field] {
            assert_eq!(take(&keys, "ctrl-e", edit, focused, false, false), Some(C::ToggleMode));
            assert_eq!(take(&keys, "ctrl-e", show, focused, false, false), Some(C::ToggleMode));
            assert_eq!(take(&keys, "ctrl-e", edit, focused, false, true), None, "a dialog is open");
            assert_eq!(take(&keys, "f11", edit, focused, false, true), Some(C::FullScreen));
        }
        assert_eq!(take(&keys, "ctrl-b", edit, control, false, true), None);
        keys.push(bind(Chord::new("KeyM", "m"), C::ToggleMode));
        assert_eq!(take(&keys, "m", edit, control, false, false), Some(C::ToggleMode));
        assert_eq!(take(&keys, "m", edit, field, false, false), None, "typed");
    }

    /// The Menu key and Shift+F10 open the cue list's context menu in both modes, not behind a dialog; plain F10 does
    /// not.
    #[test]
    fn the_context_menu_keys() {
        let keys = default_keys();
        for mode in [Mode::Edit, Mode::Show] {
            let take = |name, in_dialog| {
                let now = Situation { in_dialog, ..situation(mode, Focused::Control, &keys) };
                global_key(&press(name), &now)
            };
            assert_eq!(take("menu", false), Some(Key::CueMenu));
            assert_eq!(take("shift-menu", false), Some(Key::CueMenu));
            assert_eq!(take("shift-f10", false), Some(Key::CueMenu));
            assert_eq!(take("f10", false), None);
            assert_eq!(take("menu", true), None);
        }
    }

    #[test]
    fn the_edit_shortcuts() {
        let keys = default_keys();
        let take = |name, has_selection| {
            let now = Situation { has_selection, ..situation(Mode::Edit, Focused::Control, &keys) };
            global_key(&press(name), &now)
        };
        assert_eq!(take("ctrl-z", false), Some(Key::Undo));
        assert_eq!(take("ctrl-shift-z", false), Some(Key::Redo));
        assert_eq!(take("ctrl-y", false), Some(Key::Redo));
        assert_eq!(take("ctrl-c", false), None);
        assert_eq!(take("ctrl-c", true), Some(Key::Copy));
        assert_eq!(take("ctrl-x", true), Some(Key::Cut));
        assert_eq!(take("ctrl-shift-v", false), Some(Key::Paste(true)));
        assert_eq!(take("ctrl-a", false), Some(Key::SelectAll));
        assert_eq!(take("delete", false), None);
        assert_eq!(take("delete", true), Some(Key::Delete));
        let show = situation(Mode::Show, Focused::Control, &keys);
        assert_eq!(global_key(&press("ctrl-z"), &show), None, "not in show mode");
        assert_eq!(global_key(&press("ctrl-a"), &show), Some(Key::SelectAll), "in both modes");
        assert_eq!(key("ctrl-a", Mode::Show, Focused::TextField), None, "the field's own");
    }

    #[test]
    fn a_text_field_keeps_its_keys_but_not_go_in_show_mode() {
        assert_eq!(key("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(key("down", Mode::Edit, Focused::TextField), None);
        assert_eq!(key("ctrl-a", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("escape", Mode::Edit, Focused::TextField), Some(Action::Panic));
        assert_eq!(action("space", Mode::Show, Focused::TextField), Some(Action::Go));
        assert_eq!(key("f", Mode::Show, Focused::TextField), None);
        assert_eq!(key("down", Mode::Show, Focused::TextField), None);
    }

    /// Behind a dialog the list's keys, the clipboard and "Go to" do nothing; GO, panic and the transport keys still
    /// act. A dialog's control reached with Tab keeps Space in edit mode, not in show mode, and never Esc.
    #[test]
    fn keys_behind_a_dialog() {
        let mut keys = default_keys();
        keys.push(bind(Chord::new("KeyG", "g").ctrl(), ControlAction::FocusGoto));
        let take = |name, mode, focused| {
            let now = Situation { in_dialog: true, has_selection: true, ..situation(mode, focused, &keys) };
            global_key(&press(name), &now)
        };
        for name in ["down", "home", "ctrl-up", "delete", "ctrl-a", "ctrl-c", "ctrl-v", "ctrl-z", "ctrl-g"] {
            assert_eq!(take(name, Mode::Edit, Focused::Control), None, "{name}");
        }
        assert_eq!(take("space", Mode::Edit, Focused::Control), Some(Key::Act(Action::Go)));
        assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
        assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None, "the button clicks");
        assert_eq!(take("f", Mode::Show, Focused::Tabbed), None);
        assert_eq!(take("space", Mode::Show, Focused::Tabbed), Some(Key::Act(Action::Go)));
        assert_eq!(take("escape", Mode::Edit, Focused::Tabbed), Some(Key::Act(Action::Panic)));
    }

    /// The waveform dialog: I, O and M set its times while editing; Space plays (not from a field, nor from a control
    /// reached with Tab while editing; GO wins in show mode), Ctrl+Z/Y step through its draft.
    #[test]
    fn the_waveform_dialog_takes_space_and_undo() {
        let keys = default_keys();
        let take = |name, mode, focused| {
            let now = Situation {
                in_dialog: true,
                dialog_undo: true,
                player: true,
                ..situation(mode, focused, &keys)
            };
            global_key(&press(name), &now)
        };
        let play = Some(Key::Player(PlayerKey::Play));
        assert_eq!(take("space", Mode::Edit, Focused::Control), play);
        assert_eq!(take("shift-space", Mode::Edit, Focused::Control), play);
        assert_eq!(take("i", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::Start)));
        assert_eq!(take("shift-o", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::End)));
        assert_eq!(take("m", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::Mark)));
        assert_eq!(take("m", Mode::Edit, Focused::TextField), None);
        assert_eq!(take("m", Mode::Show, Focused::Control), None, "nothing to set in show mode");
        assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None);
        assert_eq!(take("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(take("ctrl-space", Mode::Edit, Focused::Control), None);
        assert_eq!(take("space", Mode::Show, Focused::Control), Some(Key::Act(Action::Go)), "GO wins");
        assert_eq!(take("ctrl-z", Mode::Edit, Focused::Control), Some(Key::Undo));
        assert_eq!(take("ctrl-y", Mode::Edit, Focused::Control), Some(Key::Redo));
        assert_eq!(take("ctrl-c", Mode::Edit, Focused::Control), None);
        assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
        // What is selected: also from the blocks reached with Tab, never in show mode nor from a field.
        let player = |key| Some(Key::Player(key));
        assert_eq!(take("s", Mode::Edit, Focused::Control), player(PlayerKey::Split));
        assert_eq!(take("v", Mode::Edit, Focused::Tabbed), player(PlayerKey::Vamp));
        assert_eq!(take("v", Mode::Show, Focused::Control), None);
        assert_eq!(take("v", Mode::Edit, Focused::TextField), None);
        assert_eq!(take("ctrl-v", Mode::Edit, Focused::Control), None);
        assert_eq!(take("delete", Mode::Edit, Focused::Tabbed), player(PlayerKey::Remove));
        assert_eq!(take("ctrl-d", Mode::Edit, Focused::Tabbed), player(PlayerKey::Duplicate));
        assert_eq!(take("alt-left", Mode::Edit, Focused::Control), player(PlayerKey::Earlier));
        assert_eq!(take("alt-right", Mode::Edit, Focused::Tabbed), player(PlayerKey::Later));
        assert_eq!(take("ctrl-alt-d", Mode::Edit, Focused::Control), None);
        assert_eq!(take("ctrl-d", Mode::Show, Focused::Control), None);
        assert_eq!(take("delete", Mode::Show, Focused::Control), None);
        assert_eq!(take("delete", Mode::Edit, Focused::TextField), None);
        assert_eq!(take("alt-left", Mode::Edit, Focused::TextField), None);
    }

    /// Hotkeys come after everything bound and the list's keys; not from a text field or a dialog's control reached
    /// with Tab, but behind a dialog; several cues with the same key all start.
    #[test]
    fn cue_hotkeys() {
        let keys = default_keys();
        let cue = |chord: Option<Chord>| Cue {
            hotkey: chord,
            ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
        };
        let cues = vec![
            cue(Some(Chord::new("KeyR", "r"))),
            cue(Some(Chord::new("F5", "").shift())),
            cue(Some(Chord::new("KeyR", "r"))),
            cue(None),
            // A bound key (FADE ALL) is never a hotkey.
            cue(Some(Chord::new("KeyF", "f"))),
        ];
        let show = Show { cues, ..Show::default() };
        let take = |name, mode, focused, in_dialog| {
            let now = Situation { show: &show, in_dialog, ..situation(mode, focused, &keys) };
            global_key(&press(name), &now)
        };
        assert_eq!(take("r", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
        assert_eq!(take("r", Mode::Edit, Focused::Control, true), Some(Key::Hotkey));
        assert_eq!(take("shift-f5", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
        assert_eq!(take("f5", Mode::Show, Focused::Control, false), None);
        assert_eq!(take("shift-r", Mode::Show, Focused::Control, false), None);
        assert_eq!(take("r", Mode::Show, Focused::TextField, false), None);
        assert_eq!(take("r", Mode::Edit, Focused::Tabbed, true), None);
        assert_eq!(take("f", Mode::Show, Focused::Control, false), Some(Key::Act(Action::FadeAll)));
        let started = hotkeys(&show, &press("r"));
        assert_eq!(started.cues, [(show.cues[0].id, false), (show.cues[2].id, false)]);
        assert_eq!(started.page, None);
    }

    /// A button's key starts its cue, its own or the list's, and a page's key opens it.
    #[test]
    fn soundboard_hotkeys() {
        let wait = || Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        let key = |code: &str| Some(Chord::new(code, ""));
        let held = Cue { hotkey: key("KeyR"), release_trigger: true, ..wait() };
        let listed = Cue { hotkey: key("KeyT"), ..wait() };
        let mut page = BoardPage::new("Stings".into());
        page.hotkey = key("KeyR");
        let mut link = BoardButton::link(Cell::new(1, 0), listed.id);
        let jq_show::ButtonContent::Link(content) = &mut link.content else { unreachable!() };
        content.hotkey = key("KeyT");
        let mut fade = BoardButton::action(Cell::new(2, 0), jq_show::BoardAction::FadeAll);
        let jq_show::ButtonContent::Action(content) = &mut fade.content else { unreachable!() };
        content.hotkey = key("KeyR");
        page.buttons = vec![BoardButton::own(Cell::new(0, 0), held.clone()), link, fade];
        let id = page.id;
        let show = Show { cues: vec![listed.clone()], soundboard: vec![page], ..Show::default() };
        assert_eq!(
            hotkeys(&show, &press("r")),
            Hotkeys { actions: vec![Action::FadeAll], cues: vec![(held.id, true)], page: Some(id) },
            "its own cue, the action and the page"
        );
        assert_eq!(hotkeys(&show, &press("t")).cues, [(listed.id, false)], "the same cue only once");
        let now = Situation { show: &show, ..situation(Mode::Show, Focused::Control, &[]) };
        assert_eq!(global_key(&press("t"), &now), Some(Key::Hotkey));
    }

    /// With something of the soundboard selected, the arrows move that selection; not behind a dialog.
    #[test]
    fn the_arrows_on_the_soundboard() {
        let take = |name, on_board, in_dialog| {
            let now = Situation { on_board, in_dialog, ..situation(Mode::Edit, Focused::Control, &[]) };
            global_key(&press(name), &now)
        };
        assert_eq!(take("left", true, false), Some(Key::OnBoard(-1, 0)));
        assert_eq!(take("down", true, false), Some(Key::OnBoard(0, 1)));
        assert_eq!(take("left", false, false), None);
        assert_eq!(take("down", false, false), Some(Key::Move(Move::By(1), false)));
        assert_eq!(take("down", true, true), None);
    }

    #[test]
    fn a_press_becomes_a_chord_that_matches_it() {
        let chord = |name| chord_of(&press(name)).unwrap();
        let f5 = chord("ctrl-shift-f5");
        assert_eq!((f5.code.as_str(), f5.ctrl, f5.shift, f5.alt), ("F5", true, true, false));
        assert_eq!((chord("space").code.as_str(), chord("space").label.as_str()), ("Space", " "));
        assert_eq!(chord("up").code, "ArrowUp");
        assert_eq!((chord("k").code.as_str(), chord("k").label.as_str()), ("KeyK", "k"));
        for name in ["ctrl-shift-f5", "space", "up", "delete", "alt-k", "1", "pause", "scrolllock"] {
            assert!(matches(&chord(name), &press(name)), "{name}");
        }
        assert_eq!(key_parts(&f5), [t!("key.ctrl"), t!("key.shift"), "F5".to_owned()]);
        assert_eq!(code_of_name("f13").as_deref(), Some("F13"));
        assert_eq!(code_of_name("scrolllock").as_deref(), Some("ScrollLock"));
        assert_eq!(code_of_name("ü"), None);
    }

    /// A press with its physical key, as the platform tells it.
    fn physical(name: &'static str, key_char: Option<&str>, code: &'static str) -> Press {
        let mut keystroke = Keystroke::parse(name).unwrap();
        keystroke.key_char = key_char.map(str::to_owned);
        let modifiers = keystroke.modifiers;
        Press { keystroke, physical: Some(PhysicalKey { code, modifiers }) }
    }

    /// With the physical key a chord is recorded and matched by its code: the numpad's keys are not the top row's,
    /// Numpad Enter is not Enter, a German Z is `KeyY` with "z" as its label.
    #[test]
    fn chords_by_the_physical_key() {
        let num_1 = physical("1", Some("1"), "Numpad1");
        let one = chord_of(&num_1).unwrap();
        assert_eq!(
            (one.code.as_str(), one.label.as_str(), key_label(&one).as_str()),
            ("Numpad1", "1", "Num 1")
        );
        assert!(matches(&one, &num_1));
        assert!(!matches(&one, &physical("1", Some("1"), "Digit1")));
        assert!(!matches(&Chord::new("Digit1", "1"), &num_1));
        let numpad_enter = chord_of(&physical("enter", None, "NumpadEnter")).unwrap();
        assert_eq!(
            (numpad_enter.code.as_str(), key_label(&numpad_enter)),
            ("NumpadEnter", t!("key.numpad_enter"))
        );
        assert!(!matches(&numpad_enter, &physical("enter", None, "Enter")));
        assert!(!matches(&Chord::new("Enter", "Enter"), &physical("enter", None, "NumpadEnter")));
        let german_z = physical("z", Some("z"), "KeyY");
        let z = chord_of(&german_z).unwrap();
        assert_eq!((z.code.as_str(), z.label.as_str(), key_label(&z).as_str()), ("KeyY", "z", "Z"));
        assert!(matches(&Chord::new("KeyY", "z"), &german_z));
        assert!(!matches(&Chord::new("KeyZ", "z"), &german_z), "the place, not the letter");
        // Shift+1 types "!": GPUI's keystroke leaves Shift out, the physical key keeps it.
        let mut bang = physical("!", Some("!"), "Digit1");
        bang.physical = bang.physical.map(|key| PhysicalKey { modifiers: Modifiers::shift(), ..key });
        let shift_1 = chord_of(&bang).unwrap();
        assert_eq!((shift_1.code.as_str(), shift_1.shift, shift_1.label.as_str()), ("Digit1", true, "!"));
        assert!(matches(&Chord::new("Digit1", "!").shift(), &bang));
        assert!(!matches(&Chord::new("Digit1", "1"), &bang));
        // A key held is told by its code, whatever it typed at the time.
        assert_eq!(bang.id(), "Digit1");
        assert_eq!(press("r").id(), "r");
    }

    /// Bound keys and hotkeys go by the physical key; the fixed keys by GPUI's name.
    #[test]
    fn bound_keys_by_the_physical_key() {
        let keys = [
            bind(Chord::new("Numpad1", "1"), ControlAction::Go),
            bind(Chord::new("NumpadEnter", "Enter"), ControlAction::StopAll),
        ];
        let now = situation(Mode::Show, Focused::Control, &keys);
        assert_eq!(global_key(&physical("1", Some("1"), "Numpad1"), &now), Some(Key::Act(Action::Go)));
        assert_eq!(global_key(&physical("1", Some("1"), "Digit1"), &now), None);
        assert_eq!(
            global_key(&physical("enter", None, "NumpadEnter"), &now),
            Some(Key::Act(Action::StopAll))
        );
        assert_eq!(global_key(&physical("enter", None, "Enter"), &now), None);
        assert_eq!(global_key(&physical("down", None, "Numpad2"), &now), Some(Key::Move(Move::By(1), false)));
        let cues = vec![Cue {
            hotkey: Some(Chord::new("KeyY", "z")),
            ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
        }];
        let show = Show { cues, ..Show::default() };
        let now = Situation { show: &show, ..situation(Mode::Show, Focused::Control, &[]) };
        assert_eq!(global_key(&physical("z", Some("z"), "KeyY"), &now), Some(Key::Hotkey));
        assert_eq!(global_key(&physical("y", Some("y"), "KeyZ"), &now), None);
    }

    #[test]
    fn keys_are_named_like_the_web_ui() {
        let keys = default_keys();
        assert_eq!(bound_keys(&keys, &[ControlAction::Go]), t!("key.space"));
        assert_eq!(bound_keys(&keys, &[ControlAction::FadeAll]), "F");
        assert_eq!(
            bound_keys(&keys, &[ControlAction::TogglePauseAll, ControlAction::PauseAll]),
            t!("key.pause")
        );
        assert_eq!(bound_keys(&keys, &[ControlAction::StopAll, ControlAction::Panic]), t!("key.escape"));
        assert_eq!(bound_keys(&keys, &[ControlAction::StopAll]), "");
        let two = [
            bind(Chord::new("F1", ""), ControlAction::Go),
            bind(Chord { alt: true, ..Chord::new("Numpad1", "1").ctrl() }, ControlAction::Go),
        ];
        let (ctrl, alt) = (t!("key.ctrl"), t!("key.alt"));
        assert_eq!(bound_keys(&two, &[ControlAction::Go]), format!("F1 / {ctrl} + {alt} + Num 1"));
    }
}
