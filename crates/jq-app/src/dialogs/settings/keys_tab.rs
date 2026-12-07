//! The keys tab (`ShortcutsTab.svelte`, `ShortcutRow.svelte`): the keys and learned MIDI controls of the global
//! actions in one table, grouped by what they act on, with the step sizes beside their groups' titles. Keys are part
//! of the draft; MIDI bindings are learned and saved by the backend at once, so they come from the view.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Bounds, Context, Div, ElementId, Entity, FontWeight,
    MouseButton, Pixels, Role, SharedString, Subscription, TestSupportExt, Window, canvas, div, px, radians,
    rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::LearnTarget;
use jq_core::LocalSettings;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::Chord;

use super::SettingsDialog;
use super::key_rules::{ACTION_GROUPS, bind_key, displaced_text, keys_changed, keys_of, reset_keys};
use super::search::Panel;
use crate::assets::Icon;
use crate::format::{midi_trigger, midi_trigger_short};
use crate::i18n::{t, translate};
use crate::keys::key_text;
use crate::problems::action_name;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    KeyCapture, NumberEvent, NumberField, NumberSpec, Tip, TipExt, Toggle, ToggleLook, ghost, icon, kbd,
    learning_note, midi_label, outline_content, primary, toggle_group_with, tracked,
};

/// Which actions the table shows (not while searching, which shows all).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    /// With a key or a MIDI control.
    Set,
    /// With other keys than the default.
    Changed,
}

/// A step size beside a group's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Back,
    Forward,
    End,
    Volume,
    Pan,
    Rate,
}

const STEPS: [Step; 6] = [Step::Back, Step::Forward, Step::End, Step::Volume, Step::Pan, Step::Rate];

impl Step {
    fn label(self) -> String {
        match self {
            Self::Back => t!("shortcuts.back"),
            Self::Forward => t!("shortcuts.forward"),
            Self::End => t!("shortcuts.before_end"),
            Self::Volume => t!("control.volume"),
            Self::Pan => t!("control.pan"),
            Self::Rate => t!("control.rate"),
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Back | Self::Forward | Self::End => "s",
            Self::Volume => "dB",
            Self::Pan | Self::Rate => "%",
        }
    }

    /// The field's lowest value and step.
    fn spec(self) -> NumberSpec {
        let (min, step) = match self {
            Self::Back | Self::Forward | Self::End | Self::Rate => (0.1, 1.0),
            Self::Volume => (0.1, 0.5),
            Self::Pan => (1.0, 5.0),
        };
        NumberSpec { min: Some(min), step, ..NumberSpec::default() }
    }

    /// The value as the field shows it (the pan step in percent).
    fn get(self, settings: &LocalSettings) -> f64 {
        match self {
            Self::Back => settings.jump_back,
            Self::Forward => settings.jump_forward,
            Self::End => settings.jump_end,
            Self::Volume => settings.volume_step,
            Self::Pan => (settings.pan_step * 100.0).round(),
            Self::Rate => settings.rate_step,
        }
    }

    fn set(self, settings: &mut LocalSettings, value: f64) {
        match self {
            Self::Back => settings.jump_back = value,
            Self::Forward => settings.jump_forward = value,
            Self::End => settings.jump_end = value,
            Self::Volume => settings.volume_step = value,
            Self::Pan => settings.pan_step = value / 100.0,
            Self::Rate => settings.rate_step = value,
        }
    }
}

/// The note on the last key change of an action: a fixed key it could not take, or the keys it took from other
/// actions (shown while the action still has them and they are not applied yet).
#[derive(Clone, Debug, Default)]
pub(super) struct Note {
    pub(super) fixed: Option<Chord>,
    pub(super) displaced: Vec<KeyBinding>,
}

/// What the keys tab keeps between frames.
pub struct KeysFields {
    /// Each action's two key fields.
    captures: HashMap<(ControlAction, usize), Entity<KeyCapture>>,
    steps: Vec<Entity<NumberField>>,
    pub(super) filter: Filter,
    pub(super) notes: HashMap<ControlAction, Note>,
    /// The reserved keys are shown.
    fixed_open: bool,
    /// The reserved keys were opened or closed here (the caret turns then, not when the tab is first shown).
    fixed_toggled: bool,
    /// Where the table head and the table's bottom were drawn, in the scrolled content's own coordinates (as if not
    /// scrolled), for the head that sticks to the top.
    head: Rc<Cell<Option<Bounds<Pixels>>>>,
    table_bottom: Rc<Cell<Option<Pixels>>>,
}

impl KeysFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let dialog = cx.weak_entity();
        let mut captures = HashMap::new();
        for action in ACTION_GROUPS.iter().flat_map(|group| group.actions.iter().copied()) {
            let label = action_name(action);
            for index in 0..2 {
                let name = if index == 0 {
                    t!("shortcuts.first_key", label = label.as_str())
                } else {
                    t!("shortcuts.second_key", label = label.as_str())
                };
                let capture = cx.new(|cx| KeyCapture::new(name, window, cx));
                let dialog = dialog.clone();
                capture.update(cx, |capture, _| {
                    capture.on_change(move |chord, _, cx| {
                        let _ = dialog.update(cx, |this, cx| this.set_key(action, index, chord, cx));
                    });
                });
                captures.insert((action, index), capture);
            }
        }
        let steps = STEPS
            .iter()
            .map(|&step| {
                let name = format!("{} ({})", step.label(), step.unit());
                let field = cx.new(|cx| {
                    let mut field = NumberField::new(name, step.spec(), window, cx);
                    field.set_height(space(7.0));
                    field
                });
                subscriptions.push(cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
                    if let NumberEvent::Changed(Some(value)) = *event {
                        step.set(&mut this.draft, value);
                        cx.notify();
                    }
                }));
                field
            })
            .collect();
        Self {
            captures,
            steps,
            filter: Filter::All,
            notes: HashMap::new(),
            fixed_open: false,
            fixed_toggled: false,
            head: Rc::default(),
            table_bottom: Rc::default(),
        }
    }
}

impl SettingsDialog {
    /// Sets (or removes) key `index` of `action` (`setKey`); a key it takes from another action is noted, a fixed
    /// key is refused with a note. The second field of an action without keys sets its first.
    pub(super) fn set_key(
        &mut self,
        action: ControlAction,
        index: usize,
        chord: Option<Chord>,
        cx: &mut Context<Self>,
    ) {
        let fixed =
            self.store.read(cx).show.as_ref().map(|show| show.view.fixed_keys.clone()).unwrap_or_default();
        let index = if keys_of(&self.draft.keys, action).is_empty() { 0 } else { index };
        let bound = bind_key(&self.draft.keys, action, index, chord, &fixed);
        if bound.fixed.is_none() {
            self.draft.keys = bound.keys;
        }
        self.fields.keys.notes.insert(action, Note { fixed: bound.fixed, displaced: bound.displaced });
        cx.notify();
    }

    /// Gives `action` its default keys again (`reset`).
    fn reset_keys(&mut self, action: ControlAction, cx: &mut Context<Self>) {
        let defaults =
            self.store.read(cx).show.as_ref().map(|show| show.view.default_keys.clone()).unwrap_or_default();
        let (keys, displaced) = reset_keys(&self.draft.keys, &defaults, action);
        self.draft.keys = keys;
        self.fields.keys.notes.insert(action, Note { fixed: None, displaced });
        cx.notify();
    }

    /// Every action's default keys ("Keys to default").
    fn reset_all_keys(&mut self, cx: &mut Context<Self>) {
        if let Some(defaults) = self.store.read(cx).show.as_ref().map(|show| show.view.default_keys.clone()) {
            self.draft.keys = defaults;
        }
        self.fields.keys.notes.clear();
        cx.notify();
    }

    /// Removes the learned MIDI control of `action` (`unbind`): saved at once, as the backend has the settings.
    fn unbind(&mut self, action: ControlAction, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(mut settings) = store.show.as_ref().map(|show| show.view.settings.clone()) else {
            return;
        };
        settings.midi.retain(|binding| binding.action != action);
        store.send(|reply| Request::SetSettings(Box::new(settings), reply), cx);
    }

    /// Starts or ends learning a MIDI control for `action` (`learn`). A MIDI input chosen in the draft but not
    /// applied yet is opened first, applying nothing else (`openMidiPort`); if it does not open, nothing is learned.
    fn learn(&mut self, action: ControlAction, on: bool, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let target = on.then_some(LearnTarget::Action { action });
        let Some(mut applied) = store.read(cx).show.as_ref().map(|show| show.view.settings.clone()) else {
            return;
        };
        let port = self.draft.midi_port.clone();
        if !on || port == applied.midi_port {
            store.read(cx).send(|reply| Request::MidiLearn(target, reply), cx);
            return;
        }
        applied.midi_port = port.clone();
        let answer = store.read(cx).request(|reply| Request::SetSettings(Box::new(applied), reply), cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let dialog = this.clone();
            let opened = move |store: &mut Store, cx: &mut Context<Store>| {
                let _ = dialog.update(cx, |dialog, _| dialog.initial.midi_port = port.clone());
                let midi = store.show.as_ref().map(|show| show.view.midi.clone()).unwrap_or_default();
                if midi.port.is_some() {
                    store.send(|reply| Request::MidiLearn(target, reply), cx);
                } else {
                    match midi.error {
                        Some(error) => store.show_failure(error, cx),
                        None => store.fail_key("settings.midi_failed", cx),
                    }
                }
            };
            store.update(cx, |store, cx| match answer {
                Some(Ok(revision)) => store.when_shown(revision.as_u64().unwrap_or_default(), opened, cx),
                Some(Err(e)) => store.fail(&e, cx),
                None => {}
            });
        })
        .detach();
    }
}

/// `minmax(min, grow fr)` of the table's grid: a cell taking `grow` parts of the room, at least `min` wide.
fn column(grow: f32, min: Pixels) -> Div {
    let mut cell = div().flex().items_center().min_w(min).flex_basis(px(0.0));
    cell.style().flex_grow = Some(grow);
    cell
}

/// The table's columns: `grid-cols-[minmax(10rem,1.1fr)_1fr_1fr_minmax(9.5rem,1fr)_1.75rem] gap-2`.
fn columns(cells: [AnyElement; 5]) -> Div {
    let [action, first, second, midi, reset] = cells;
    div()
        .flex()
        .items_center()
        .gap(space(2.0))
        .child(column(1.1, space(40.0)).child(action))
        .child(column(1.0, px(0.0)).child(first))
        .child(column(1.0, px(0.0)).child(second))
        .child(column(1.0, space(38.0)).child(midi))
        .child(div().flex().flex_none().w(space(7.0)).child(reset))
}

/// A caption of the table head (`text-[11px] tracking-[0.06em] uppercase text-muted-foreground`).
fn caption(text_: &str, window: &Window) -> AnyElement {
    let size = 11.0;
    div()
        .flex()
        .min_w_0()
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(tracked(
            &text_.to_uppercase(),
            gpui_kit::font(font::SANS),
            px(size),
            px(16.0),
            px(size * 0.06),
            window,
        ))
        .into_any_element()
}

/// The `sm` ghost button with a text (`min-h-7 rounded-md px-2.5 text-xs`).
fn ghost_text(id: impl Into<ElementId>, label: String, cx: &App) -> gpui_kit::component::button::Button {
    let label: SharedString = label.into();
    ghost(id, true, cx)
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .child(outline_content().text(text::XS).child(label))
}

/// The `sm` primary button (`min-h-7 rounded-md px-2.5 text-xs`), disabled at 45 %.
fn primary_small(
    id: impl Into<ElementId>,
    label: String,
    enabled: bool,
    cx: &App,
) -> gpui_kit::component::button::Button {
    let label: SharedString = label.into();
    primary(id, cx)
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .disabled(!enabled)
        .when(!enabled, |this| this.opacity(0.45).cursor_not_allowed())
        .child(outline_content().text(text::XS).child(label))
}

/// The `icon-xs` ghost button (`size-6 rounded-md`).
fn ghost_icon(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: String,
    cx: &App,
) -> gpui_kit::component::button::Button {
    ghost(id, true, cx)
        .size(space(6.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(label)
        .child(icon(glyph, px(14.0 * 1.2)))
}

/// Whether the filter shows `action` (`shown`).
fn shown(
    action: ControlAction,
    filter: Filter,
    keys: &[KeyBinding],
    defaults: &[KeyBinding],
    applied: &LocalSettings,
) -> bool {
    match filter {
        Filter::All => true,
        Filter::Changed => keys_changed(keys, defaults, action),
        Filter::Set => {
            !keys_of(keys, action).is_empty() || applied.midi.iter().any(|binding| binding.action == action)
        }
    }
}

pub fn keys_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let Some((applied, defaults, fixed, learning)) = this.store.read(cx).show.as_ref().map(|show| {
        let view = &show.view;
        (view.settings.clone(), view.default_keys.clone(), view.fixed_keys.clone(), view.midi.learning)
    }) else {
        return;
    };
    let draft = this.draft.clone();
    let filter = this.fields.keys.filter;
    let filter = if panel.searching() { Filter::All } else { filter };

    panel.description(t!(
        "shortcuts.description",
        modifiers = format!("{}, {} / {}", t!("key.ctrl"), t!("key.alt"), t!("key.shift")),
        del = t!("key.delete")
    ));
    panel.above(|| {
        let dialog = cx.weak_entity();
        let items = vec![
            Toggle { value: Filter::All, label: t!("shortcuts.all").into() },
            Toggle { value: Filter::Set, label: t!("shortcuts.assigned").into() },
            Toggle { value: Filter::Changed, label: t!("shortcuts.changed").into() },
        ];
        let look = ToggleLook { small: true, disabled: false };
        let group = toggle_group_with(
            "shortcuts-filter",
            items,
            Some(filter),
            look,
            move |filter, _, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.fields.keys.filter = filter;
                    cx.notify();
                });
            },
            window,
            cx,
        )
        .aria_label(SharedString::from(t!("shortcuts.filter")));
        let reset = primary_small("shortcuts-reset-all", t!("shortcuts.keys_default"), true, cx)
            .on_click(cx.listener(|this, _, _, cx| this.reset_all_keys(cx)));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(2.0))
            .child(group)
            .child(div().ml_auto().child(reset))
            .into_any_element()
    });
    let (head, bottom) = (this.fields.keys.head.clone(), this.fields.keys.table_bottom.clone());
    let (scroll, scrolled) = (this.scroll.clone(), this.scroll.clone());
    panel.table(
        || {
            let measure = canvas(
                move |bounds, _, _| {
                    let offset = scroll.offset();
                    head.set(Some(Bounds::new(bounds.origin - offset, bounds.size)));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();
            table_head(window).relative().child(measure).into_any_element()
        },
        || {
            canvas(
                move |bounds, _, _| bottom.set(Some(bounds.bottom() - scrolled.offset().y)),
                |_, _, _, _| {},
            )
            .size_full()
            .into_any_element()
        },
    );

    let mut any = false;
    for group in ACTION_GROUPS.iter() {
        let actions: Vec<ControlAction> = group
            .actions
            .iter()
            .copied()
            .filter(|action| shown(*action, filter, &draft.keys, &defaults, &applied))
            .collect();
        if actions.is_empty() {
            continue;
        }
        any = true;
        let steps: &[usize] = match group.id {
            "jump" => &[0, 1, 2],
            "level" => &[3, 4, 5],
            _ => &[],
        };
        panel.group_of(translate(group.title, &[]), group.scope.map(|scope| translate(scope, &[])), || {
            (!steps.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space(3.0))
                    .children(steps.iter().map(|&at| {
                        let step = STEPS[at];
                        let field = this.fields.keys.steps[at].clone();
                        let value = step.get(&draft);
                        field.update(cx, |field, cx| field.show(Some(value), false, window, cx));
                        div()
                            .flex()
                            .items_center()
                            .gap(space(1.5))
                            .text(text::XS)
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(step.label())
                            .child(div().w(space(16.0)).child(field))
                            .child(step.unit())
                    }))
                    .into_any_element()
            })
        });
        for action in actions {
            let name = action_name(action);
            let keys = keys_of(&draft.keys, action);
            let midi =
                applied.midi.iter().find(|binding| binding.action == action).map(|binding| binding.trigger);
            let fixed_key =
                (action == ControlAction::Panic).then(|| Chord::new(jq_core::keys::PANIC_KEY, "Escape"));
            let mut words = vec![
                t!("shortcuts.keywords"),
                if action == ControlAction::Panic { "Escape".to_owned() } else { String::new() },
                group.keywords.map(|keywords| translate(keywords, &[])).unwrap_or_default(),
            ];
            words.extend(fixed_key.iter().map(key_text));
            words.extend(keys.iter().map(key_text));
            if let Some(trigger) = &midi {
                words.push(format!("{} {}", midi_trigger(trigger), midi_trigger_short(trigger)));
            }
            let note = this.fields.keys.notes.get(&action).cloned();
            panel.plain_row(name.clone(), words.join(" "), || {
                let message = note.and_then(|note| match note.fixed {
                    Some(chord) => Some((true, t!("keys.fixed", key = key_text(&chord)))),
                    None => displaced_text(&note.displaced, action, &draft.keys, &applied.keys)
                        .map(|text_| (false, text_)),
                });
                let row = Row {
                    action,
                    name,
                    fixed_key,
                    keys,
                    midi: if action.keys_only() { None } else { Some(midi) },
                    learning: learning == Some(LearnTarget::Action { action }),
                    can_learn: draft.midi_port.is_some(),
                    changed: keys_changed(&draft.keys, &defaults, action),
                    message,
                };
                shortcut_row(this, row, cx)
            });
        }
    }
    if !any {
        panel.table_empty(if filter == Filter::Changed {
            t!("shortcuts.all_default")
        } else {
            t!("shortcuts.none_assigned")
        });
    }

    let (open, toggled) = (this.fields.keys.fixed_open, this.fields.keys.fixed_toggled);
    panel.below(|| fixed_keys(open, toggled, &fixed, cx));
}

/// The table head (`grid … border-b border-line bg-card py-1.5`): the captions over the columns.
fn table_head(window: &Window) -> Div {
    columns([
        caption(&t!("field.action"), window),
        caption(&t!("shortcuts.key"), window),
        caption(&t!("shortcuts.key2"), window),
        caption("MIDI", window),
        div().into_any_element(),
    ])
    .border_b_1()
    .border_color(rgb(color::LINE))
    .bg(rgb(color::CARD))
    .py(space(1.5))
}

/// The table head sticking to the top of the dialog's scroll area (`sticky top-0 z-10`), drawn as a copy over the
/// content of `viewport` (the scroll area's box) once the head has scrolled above it; pushed up and away with the
/// table's end, as a sticky element stays inside its table. The places are from the last frame, in the content's own
/// coordinates, so they hold while it scrolls.
pub(super) fn stuck_head(
    fields: &KeysFields,
    scroll: &gpui_kit::ScrollHandle,
    viewport: Bounds<Pixels>,
    window: &Window,
) -> Option<AnyElement> {
    let head = fields.head.get()?;
    let bottom = fields.table_bottom.get()?;
    // The top of what is shown, in the content's coordinates.
    let top = viewport.origin.y - scroll.offset().y;
    if head.origin.y >= top {
        return None;
    }
    let at = (bottom - head.size.height - top).min(px(0.0));
    if at <= -head.size.height {
        return None;
    }
    Some(
        table_head(window)
            .id("shortcuts-stuck-head")
            .test_support()
            .absolute()
            .top(at)
            .left(head.origin.x - viewport.origin.x)
            .w(head.size.width)
            .occlude()
            .into_any_element(),
    )
}

/// What a row of the table shows (`ShortcutRow`'s props).
struct Row {
    action: ControlAction,
    name: String,
    /// A key the action always has (Esc for panic); it cannot be changed.
    fixed_key: Option<Chord>,
    keys: Vec<Chord>,
    /// The learned control: `None` for an action that takes no MIDI, `Some(None)` for none learned yet.
    midi: Option<Option<jq_show::MidiTrigger>>,
    learning: bool,
    can_learn: bool,
    /// The keys differ from the defaults.
    changed: bool,
    /// A note on the last key change, `true` where it was refused.
    message: Option<(bool, String)>,
}

/// A global action in the table (`ShortcutRow`): its name (bold, with the fixed key and the changed dot), two key
/// fields, the MIDI cell, the reset button while changed, and the note on the last change below the fields.
fn shortcut_row(this: &mut SettingsDialog, row: Row, cx: &mut Context<SettingsDialog>) -> AnyElement {
    let action = row.action;
    let key = serde_json::to_value(action)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let id = |part: &str| ElementId::Name(format!("shortcut-{key}-{part}").into());

    let fixed = row.fixed_key.as_ref().map(|chord| {
        let shown = key_text(chord);
        div()
            .id(id("fixed"))
            .role(Role::Label)
            .aria_label(SharedString::from(t!("shortcuts.fixed_key", key = shown.as_str())))
            .flex()
            .flex_none()
            .child(kbd(shown))
            .with_tip(Tip::new(t!("shortcuts.fixed_tip")))
    });
    let changed_dot = row.changed.then(|| {
        div()
            .id(id("changed"))
            .role(Role::Image)
            .aria_label(SharedString::from(t!("settings.changed")))
            .flex_none()
            .size(px(7.0))
            .rounded(radius::FULL)
            .bg(rgb(color::PRIMARY))
            .test_support()
    });
    let label = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(space(1.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().min_w_0().child(row.name.clone()))
        .children(fixed)
        .children(changed_dot)
        .into_any_element();

    let captures = &this.fields.keys.captures;
    let first = captures.get(&(action, 0)).cloned();
    let second = captures.get(&(action, 1)).cloned();
    let placeholder: SharedString =
        if row.fixed_key.is_some() { t!("shortcuts.no_other") } else { t!("trigger.unassigned") }.into();
    let mut capture = |entity: Option<Entity<KeyCapture>>,
                       value: Option<Chord>,
                       placeholder: SharedString,
                       disabled| {
        match entity {
            Some(entity) => {
                entity.update(cx, |capture, cx| capture.show(value, Some(placeholder), disabled, false, cx));
                div().w_full().min_w_0().child(entity).into_any_element()
            }
            None => div().into_any_element(),
        }
    };
    let first = capture(first, row.keys.first().cloned(), placeholder, false);
    let second = capture(second, row.keys.get(1).cloned(), "–".into(), row.keys.is_empty());

    let cell = div().flex().w_full().min_w_0().items_center().gap(space(1.0));
    let midi = match row.midi {
        None => cell.child(
            div()
                .text(text::XS)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(t!("actions.scope.keys_only")),
        ),
        Some(_) if row.learning => cell.child(learning_note(id("learning"), cx)).child(
            ghost_text(id("learn-cancel"), t!("common.cancel"), cx)
                .on_click(cx.listener(move |this, _, _, cx| this.learn(action, false, cx))),
        ),
        Some(Some(trigger)) => cell.child(midi_label(id("midi"), &trigger)).child(
            ghost_icon(id("unbind"), Icon::X, t!("shortcuts.remove_midi", label = row.name.as_str()), cx)
                .on_click(cx.listener(move |this, _, _, cx| this.unbind(action, cx))),
        ),
        Some(None) => {
            let learn = primary_small(id("learn"), t!("trigger.learn"), row.can_learn, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.learn(action, true, cx)));
            let wrap = div().id(id("learn-wrap")).flex().child(learn);
            let wrap = if row.can_learn { wrap } else { wrap.with_tip(Tip::new(t!("shortcuts.learn_tip"))) };
            cell.child(wrap)
        }
    }
    .into_any_element();

    let reset = if row.changed {
        div()
            .id(id("reset-wrap"))
            .flex()
            .child(
                ghost_icon(
                    id("reset"),
                    Icon::ArrowCounterClockwiseRegular,
                    t!("shortcuts.default_keys_of", label = row.name.as_str()),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.reset_keys(action, cx))),
            )
            .with_tip(Tip::new(t!("shortcuts.default_keys")))
            .into_any_element()
    } else {
        div().into_any_element()
    };

    // `col-start-2 col-end-[-1] px-2 pb-0.5 text-xs`: below the key fields, as wide as the columns after the name.
    let message = row.message.map(|(error, text_)| {
        let mut rest = div()
            .flex_basis(space(13.0))
            .min_w_0()
            .px(space(2.0))
            .pb(px(2.0))
            .text(text::XS)
            .text_color(rgb(if error { color::STOP_SOFT } else { color::FADE_SOFT }))
            .child(text_);
        rest.style().flex_grow = Some(3.0);
        div().flex().gap(space(2.0)).child(column(1.1, space(40.0))).child(rest)
    });
    div()
        .id(id("row"))
        .role(Role::Group)
        .aria_label(SharedString::from(row.name))
        .flex()
        .flex_col()
        .gap(space(2.0))
        .py(space(1.0))
        .text(text::arbitrary(13.0))
        .child(columns([label, first, second, midi, reset]))
        .children(message)
        .test_support()
        .into_any_element()
}

/// The reserved keys (`<details>`): `rounded-lg border border-line bg-panel-2 px-3 py-2`, the summary `text-xs
/// text-muted-foreground` with its caret, open the keys as `kbd`s (`flex flex-wrap gap-1.5 pt-2`).
fn fixed_keys(open: bool, toggled: bool, fixed: &[Chord], cx: &mut Context<SettingsDialog>) -> AnyElement {
    // `transition-transform group-open:rotate-90`: 150 ms, `cubic-bezier(0.4, 0, 0.2, 1)`; still with reduced motion.
    let quarter = std::f32::consts::FRAC_PI_2;
    let caret = icon(Icon::CaretRight, px(12.0));
    let caret = if toggled && !cx.reduce_motion() {
        let easing = |progress: f32| {
            gpui_kit::base::Easing::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.2, y2: 1.0 }.sample(progress)
        };
        caret
            .with_animation(
                ElementId::Name(format!("shortcuts-fixed-caret-{open}").into()),
                Animation::new(Duration::from_millis(150)).with_easing(easing),
                move |caret, progress| {
                    caret.rotate(radians(quarter * if open { progress } else { 1.0 - progress }))
                },
            )
            .into_any_element()
    } else {
        caret.rotate(radians(if open { quarter } else { 0.0 })).into_any_element()
    };
    let summary = BaseButton::new("shortcuts-fixed")
        .accessibility_label(t!("shortcuts.fixed_keys"))
        .aria_expanded(open)
        .on_click(cx.listener(|this, _, _, cx| {
            this.fields.keys.fixed_open = !this.fields.keys.fixed_open;
            this.fields.keys.fixed_toggled = true;
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .flex()
        .items_center()
        .gap(space(1.5))
        .cursor_pointer()
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(div().flex().flex_none().child(caret))
        .child(t!("shortcuts.fixed_keys"));
    let keys = open.then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap(space(1.5))
            .pt(space(2.0))
            .children(fixed.iter().map(|chord| kbd(key_text(chord))))
    });
    div()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::LINE))
        .bg(rgb(color::PANEL_2))
        .px(space(3.0))
        .py(space(2.0))
        .child(summary)
        .children(keys)
        .into_any_element()
}
