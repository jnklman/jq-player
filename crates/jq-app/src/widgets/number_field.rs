//! The number field with its step arrows, and the runs of quick steps.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, Entity, EventEmitter, Focusable, Global, IntoElement, MouseButton, Pixels,
    SharedString, Subscription, Task, TestSupportExt, TextAlign, Window, div, px, rgb,
};

use super::controls::clickable;
use super::text_input::text_input;
use super::{icon, sends_on_blur};
use crate::assets::Icon;
use crate::i18n::t;
use crate::input::{clamp, parse_number, plain_number};
use crate::theme::{StyleExt, color, radius, space, text};

/// What a [`NumberField`] says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberEvent {
    /// A new value, clamped and rounded as the field says; `None`: emptied (only an optional field).
    Changed(Option<f64>),
}

/// The bounds of a [`NumberField`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NumberSpec {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: f64,
    pub integer: bool,
    /// Emptying it sends `None`; otherwise it puts the value back.
    pub optional: bool,
}

impl NumberSpec {
    /// Whether a number below zero can be entered.
    fn negative(&self) -> bool {
        self.min.is_none_or(|min| min < 0.0)
    }
}

/// Whether `text` can be typed into a field of `spec` on the way to a number: digits, a minus at the start where the
/// field takes numbers below zero, one decimal sign (`.` or `,`) where it takes fractions.
pub(super) fn typeable(text_: &str, spec: &NumberSpec) -> bool {
    let text_ = text_.trim();
    let unsigned = match text_.strip_prefix(['-', '\u{2212}']) {
        Some(rest) if spec.negative() => rest,
        Some(_) => return false,
        None => text_,
    };
    let mut decimal_signs = 0;
    unsigned.chars().all(|c| {
        if c == '.' || c == ',' {
            decimal_signs += 1;
            !spec.integer && decimal_signs == 1
        } else {
            c.is_ascii_digit()
        }
    })
}

/// The number a placeholder stands for, where it shows one (a playlist item's default "100", "±0"); a step from an
/// empty field starts there.
fn placeholder_number(placeholder: &str) -> Option<f64> {
    parse_number(placeholder.trim().trim_start_matches('±'))
}

/// What an entry `text` in a field of `spec` that showed `value` comes to: `Ok(new value)` to send (clamped, rounded),
/// `Err(text)` to show again.
pub fn commit(text_: &str, value: Option<f64>, spec: &NumberSpec) -> Result<Option<f64>, String> {
    let shown = || value.map(plain_number).unwrap_or_default();
    match parse_number(text_) {
        None if spec.optional && text_.trim().is_empty() => Ok(None),
        None => Err(shown()),
        Some(parsed) => {
            let next = clamp(if spec.integer { parsed.round() } else { parsed }, spec.min, spec.max);
            Ok(Some(next))
        }
    }
}

/// The longest pause between two steps that still belong together ([`step_run`]), of a field, of a fader's keys and of
/// the step keys on the selected cue.
pub const RUN_GAP: Duration = Duration::from_secs(1);

/// How long a step arrow is held before it steps again, as a browser's number input does.
const HOLD_DELAY: Duration = Duration::from_millis(400);
/// The pause between the steps of a held arrow after the first repeat.
const HOLD_REPEAT: Duration = Duration::from_millis(50);

/// The run of quick steps the change being sent belongs to (see [`step_run`]).
#[derive(Default)]
struct StepRun {
    current: Option<u64>,
    /// The last id given to a run.
    last: u64,
}

impl Global for StepRun {}

/// While a [`NumberField`] says it was stepped (Up, Down, its arrows): the id of the run of quick steps that step
/// belongs to. What is changed under the same id counts as one step of the undo history.
pub fn step_run(cx: &App) -> Option<u64> {
    cx.try_global::<StepRun>().and_then(|run| run.current)
}

/// A new run of quick steps, for steps that are not a [`NumberField`]'s (the step keys on the selected cue).
pub fn new_step_run(cx: &mut App) -> u64 {
    let runs = cx.default_global::<StepRun>();
    runs.last += 1;
    runs.last
}

/// Does `change` with [`step_run`] giving `run`, so that what it edits belongs to that run.
pub fn in_step_run<C: std::borrow::BorrowMut<App>>(
    run: Option<u64>,
    cx: &mut C,
    change: impl FnOnce(&mut C),
) {
    let set =
        |run, cx: &mut C| std::mem::replace(&mut cx.borrow_mut().default_global::<StepRun>().current, run);
    let before = set(run, cx);
    change(cx);
    set(before, cx);
}

/// The key context round a [`NumberField`]'s input: Up and Down are freed from the input there
/// (`keys::bind_overlay_keys`), so the field steps with them.
pub const NUMBER_FIELD: &str = "NumberField";

/// A number field: an input that takes only what can become a number ([`typeable`]), whose entry is sent when it is
/// left or Enter is pressed (clamped to `min`/`max`, rounded with `integer`; anything not a number puts the value
/// back), and the step arrows at its right while it is hovered or focused, which step on press and again and again while
/// held ([`NumberField::hold`]); Up and Down step it as the arrows do,
/// sending at once, quick steps in a row as one run ([`step_run`]); an empty one steps from what it stands for
/// ([`NumberField::step_from`]) or the number its placeholder shows. The value shown follows [`NumberField::show`]
/// while the field is not being typed in.
pub struct NumberField {
    pub(super) input: Entity<InputState>,
    spec: NumberSpec,
    /// The accessible name.
    name: SharedString,
    value: Option<f64>,
    disabled: bool,
    hovered: bool,
    /// After the number, where the arrows are while the field is not focused.
    unit: Option<SharedString>,
    /// Without a unit, the value in the monospaced font at `text::XS` (a mark's time).
    mono: bool,
    /// Without arrows ([`NumberField::set_narrow`]).
    narrow: bool,
    placeholder: SharedString,
    /// Where a step from the empty field starts when its placeholder shows no number (see [`NumberField::step_from`]).
    origin: Option<f64>,
    /// The spec as the input's check of what is typed reads it ([`typeable`]).
    typing: Rc<Cell<NumberSpec>>,
    /// Another height than `space(8)` (`space(7)` for a small one).
    height: Option<Pixels>,
    /// The text last put into the input (a different one was typed and not yet committed).
    synced: String,
    /// The run of steps under way and when the last one was.
    run: Option<(u64, Instant)>,
    /// While a step arrow is held: what steps it again and again (see [`NumberField::hold`]).
    held: Option<Task<()>>,
    /// Called with every change besides the event (set by [`NumberField::on_change`]).
    on_change: Option<Rc<NumberHandler>>,
    _subscription: Subscription,
}

/// What a [`NumberField`] calls with a change.
type NumberHandler = dyn Fn(Option<f64>, &mut Window, &mut App);

impl EventEmitter<NumberEvent> for NumberField {}

impl NumberField {
    pub fn new(
        name: impl Into<SharedString>,
        spec: NumberSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let typing = Rc::new(Cell::new(spec));
        let check = typing.clone();
        let input =
            cx.new(|cx| InputState::new(window, cx).validate(move |text_, _| typeable(text_, &check.get())));
        let subscription =
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.commit(window, cx);
                    window.blur(cx);
                }
                _ if sends_on_blur(input.entity_id(), event, Self::commit, cx) => {
                    this.commit(window, cx);
                    this.follow(window, cx);
                }
                // Emptied or no longer empty: the placeholder's font (see `render`).
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        Self {
            input,
            spec,
            name: name.into(),
            value: None,
            disabled: false,
            hovered: false,
            unit: None,
            mono: false,
            narrow: false,
            placeholder: SharedString::default(),
            origin: None,
            typing,
            height: None,
            synced: String::new(),
            run: None,
            held: None,
            on_change: None,
            _subscription: subscription,
        }
    }

    /// The accessible name as of now: set when drawing, it follows the language.
    pub fn set_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        let name = name.into();
        if self.name != name {
            self.name = name;
            cx.notify();
        }
    }

    /// Calls `handler` with each change (for a field kept in a keyed state, which has no subscriber); replaces the
    /// handler set before. It runs inside this field's update.
    pub fn on_change(&mut self, handler: impl Fn(Option<f64>, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// Bounds, unit and placeholder as of now (they may follow the edited cues: a mixed value is optional).
    pub fn configure(
        &mut self,
        spec: NumberSpec,
        unit: Option<SharedString>,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spec = spec;
        self.typing.set(spec);
        if unit != self.unit {
            self.unit = unit;
            let align = if self.unit.is_some() { TextAlign::Right } else { TextAlign::Left };
            self.input.update(cx, |input, cx| input.set_text_align(align, cx));
            cx.notify();
        }
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        }
    }

    /// What an empty field stands for, where its placeholder says it in words ("file end": the file's length): a step
    /// from the empty field starts there. Set when drawing, with the placeholder.
    pub fn step_from(&mut self, origin: Option<f64>) {
        self.origin = origin;
    }

    /// Another height than `space(8)` (e.g. `space(7)`).
    pub fn set_height(&mut self, height: Pixels) {
        self.height = Some(height);
    }

    /// The value in the monospaced font at `text::XS` (a field without a unit).
    pub fn set_mono(&mut self, mono: bool, cx: &mut Context<Self>) {
        if self.mono != mono {
            self.mono = mono;
            cx.notify();
        }
    }

    /// For a narrow place: no arrows and no room for them, the number in the middle. The keys still step it.
    pub fn set_narrow(&mut self, cx: &mut Context<Self>) {
        self.narrow = true;
        self.input.update(cx, |input, cx| input.set_text_align(TextAlign::Center, cx));
    }

    fn changed(&mut self, next: Option<f64>, window: &mut Window, cx: &mut Context<Self>) {
        self.value = next;
        cx.emit(NumberEvent::Changed(next));
        if let Some(handler) = self.on_change.clone() {
            handler(next, window, cx);
        }
    }

    /// The text in the field and its placeholder.
    #[cfg(test)]
    pub fn shown_text(&self, cx: &App) -> (SharedString, SharedString) {
        (self.input.read(cx).value(), self.placeholder.clone())
    }

    /// Takes the focus, its text selected (to type over it).
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Whether the field is being typed in.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    /// The value from the show, shown unless the field is being typed in; `disabled` takes the arrows away.
    pub fn show(&mut self, value: Option<f64>, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.value = value;
        if disabled != self.disabled {
            self.disabled = disabled;
            cx.notify();
        }
        self.follow(window, cx);
    }

    /// Puts the value into the input. Not while the field is typed in, nor while what was typed waits for the field's
    /// blur, which comes after the frame that drew the field without the focus.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value();
        if self.input.focus_handle(cx).is_focused(window) || current.as_ref() != self.synced {
            return;
        }
        let text_ = self.value.map(plain_number).unwrap_or_default();
        if current.as_ref() != text_ {
            self.synced = text_.clone();
            self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
        }
    }

    /// Sends what was typed. Nothing typed sends nothing, also when the value changed meanwhile.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        if typed == self.synced {
            return;
        }
        match commit(&typed, self.value, &self.spec) {
            Ok(next) => {
                let text_ = next.map(plain_number).unwrap_or_default();
                self.synced = text_.clone();
                if text_ != typed {
                    self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
                }
                if next != self.value {
                    self.run = None;
                    self.changed(next, window, cx);
                }
            }
            Err(text_) => {
                self.synced = text_.clone();
                self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
            }
        }
    }

    /// A step arrow: as the arrow keys of a number input, then sent.
    fn step_by(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        let from = parse_number(&typed)
            .or(self.value)
            .or(self.origin)
            .or_else(|| placeholder_number(&self.placeholder))
            .unwrap_or(0.0);
        let next = clamp(from + direction * self.spec.step, self.spec.min, self.spec.max);
        let next = parse_number(&plain_number(next)).unwrap_or(next);
        self.synced = plain_number(next);
        self.input.update(cx, |input, cx| input.set_value(plain_number(next), window, cx));
        if Some(next) != self.value {
            let now = cx.background_executor().now();
            let run = match self.run {
                Some((run, last)) if now.saturating_duration_since(last) <= RUN_GAP => run,
                _ => new_step_run(cx),
            };
            self.run = Some((run, now));
            in_step_run(Some(run), cx, |cx| self.changed(Some(next), window, cx));
        }
    }

    /// A step arrow pressed: one step at once, then, held for [`HOLD_DELAY`], one every [`HOLD_REPEAT`] until it is
    /// let go ([`NumberField::release`]). The steps are one run, so one step of the undo history.
    fn hold(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.step_by(direction, window, cx);
        self.held = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            while this.update_in(cx, |this, window, cx| this.step_by(direction, window, cx)).is_ok() {
                cx.background_executor().timer(HOLD_REPEAT).await;
            }
        }));
    }

    /// A held step arrow let go (or gone): it steps no more.
    fn release(&mut self) {
        self.held = None;
    }

    fn arrow(&self, direction: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, glyph, label) = if direction > 0.0 {
            ("increase", Icon::CaretUp, t!("input.increase"))
        } else {
            ("decrease", Icon::CaretDown, t!("input.decrease"))
        };
        clickable(
            div()
                .id(id)
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .flex()
                .h(space(3.5))
                .w(space(4.0))
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .hover(|style| style.bg(rgb(color::ACCENT)).text_color(rgb(color::FG)))
                .child(icon(glyph, px(12.0))),
        )
        // The pointer steps on press and keeps stepping while held; a click from the keyboard or assistive
        // technology steps once.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.hold(direction, window, cx);
            }),
        )
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.release()))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.release()))
        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            cx.stop_propagation();
            if !matches!(e, ClickEvent::Mouse(_)) {
                this.step_by(direction, window, cx);
            }
        }))
    }
}

impl Render for NumberField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        // With a unit the arrows take its place while the field has the focus; without, they show on hover too.
        let shows_arrows =
            !self.disabled && !self.narrow && (focused || (self.hovered && self.unit.is_none()));
        if !shows_arrows {
            // Gone, the arrow would never hear that it was let go.
            self.release();
        }
        // They lie over the unit, which keeps its width: the number stays where it is.
        let arrows = shows_arrows.then(|| {
            let arrows = div().flex().flex_col().child(self.arrow(1.0, cx)).child(self.arrow(-1.0, cx));
            let over = div().flex().items_center().justify_center();
            over.when(self.unit.is_some(), |this| this.absolute().inset_0()).child(arrows)
        });
        let unit = self.unit.clone().map(|unit| {
            div()
                .pr(space(0.5))
                .text(text::XS)
                .text_color(rgb(color::DIM))
                .whitespace_nowrap()
                .when(shows_arrows, |this| this.invisible())
                .child(unit)
        });
        // A `space(1)` gap after the text, then the cell of the unit and the arrows, centred.
        let suffix = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .min_w(space(4.0))
            .ml(space(1.0));
        div()
            .id("number-field")
            .key_context(NUMBER_FIELD)
            .w_full()
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                let direction = match e.keystroke.key.as_str() {
                    "up" => 1.0,
                    "down" => -1.0,
                    _ => return,
                };
                if this.disabled || e.keystroke.modifiers.modified() {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                this.step_by(direction, window, cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .child(
                text_input(&self.input, self.disabled)
                    .aria_label(self.name.clone())
                    .pr(space(1.0))
                    .when_some(self.height, |this, height| this.h(height))
                    .when(self.unit.is_some(), |this| {
                        // The value monospaced at 13 px; empty, the placeholder in the sans font at `text::XS`
                        // (gpui-base draws a placeholder in the input's own font, and "unchanged" in the mono would run
                        // into the unit).
                        let this = this.text_right();
                        if self.input.read(cx).value().is_empty() {
                            this.text(text::XS)
                        } else {
                            this.mono().text_size(px(13.0))
                        }
                    })
                    .when(self.mono && self.unit.is_none(), |this| this.mono().text(text::XS))
                    .map(|this| {
                        if self.narrow {
                            // The element's own alignment wins over the input's.
                            this.px(space(1.0)).text_center()
                        } else {
                            this.suffix(suffix.children(unit).children(arrows))
                        }
                    }),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_clamped_rounded_or_put_back() {
        let spec =
            NumberSpec { min: Some(-40.0), max: Some(-6.0), step: 1.0, integer: true, optional: false };
        assert_eq!(commit("-14,4", Some(-14.0), &spec), Ok(Some(-14.0)));
        assert_eq!(commit("0", Some(-14.0), &spec), Ok(Some(-6.0)));
        assert_eq!(commit("-99", Some(-14.0), &spec), Ok(Some(-40.0)));
        assert_eq!(commit("abc", Some(-14.0), &spec), Err("-14".into()));
        assert_eq!(commit("", Some(-14.0), &spec), Err("-14".into()));
        let optional = NumberSpec { optional: true, ..spec };
        assert_eq!(commit(" ", Some(-14.0), &optional), Ok(None));
    }

    /// The arrows take the unit's place without moving the number.
    #[gpui_kit::test]
    fn the_number_stays_where_it_is_when_the_arrows_come(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        for unit in ["dB", "s", "semitones"] {
            let window = cx.add_window(|window, cx| {
                let mut field = NumberField::new("Level", NumberSpec::default(), window, cx);
                field.configure(NumberSpec::default(), Some(unit.into()), "".into(), window, cx);
                field.show(Some(-12.5), false, window, cx);
                field
            });
            let mut number = |focus: bool| {
                if focus {
                    window.update(cx, |field, window, cx| field.focus(window, cx)).unwrap();
                }
                for _ in 0..2 {
                    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
                    cx.run_until_parked();
                }
                window
                    .update(cx, |field, window, cx| {
                        assert_eq!(field.input.focus_handle(cx).is_focused(window), focus);
                        field.input.read(cx).range_to_bounds(&(0..1)).unwrap()
                    })
                    .unwrap()
            };
            let before = number(false);
            assert_eq!(number(true), before, "{unit}");
        }
    }

    /// A box is as high as it is told to be, however low.
    #[gpui_kit::test]
    fn a_low_field_keeps_its_height(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        for height in [20.0, 26.0, 28.0, 32.0] {
            let window = cx.add_window(|window, cx| {
                let mut field = NumberField::new("Level", NumberSpec::default(), window, cx);
                field.set_height(px(height));
                field
            });
            let input = window.update(cx, |field, _, _| ("input", field.input.entity_id())).unwrap();
            let drawn = cx
                .update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    window.find(input).bounds().size.height
                })
                .unwrap();
            assert_eq!(drawn, px(height));
        }
    }

    struct Stepper(Entity<NumberField>);

    impl Render for Stepper {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(200.0)).child(self.0.clone())
        }
    }

    /// Up and Down step a focused number field and send it at once, within its bounds; with a modifier they don't.
    #[gpui_kit::test]
    fn up_and_down_step_a_number_field(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(0.0), max: Some(2.0), step: 1.0, integer: true, optional: false };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Channels", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.show(Some(1.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        for key in ["up", "up", "down", "ctrl-down"] {
            window.update(|window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            });
        }
        assert_eq!(*sent.borrow(), vec![Some(2.0), Some(1.0)], "the second Up stops at the maximum");
    }

    /// Quick steps in a row are one run, also the other way; a pause or an entry typed in between begins another.
    #[gpui_kit::test]
    fn quick_steps_are_one_run(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let runs = Rc::new(RefCell::new(Vec::new()));
        let seen = runs.clone();
        let spec = NumberSpec { step: 1.0, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Level", spec, window, cx);
                field.on_change(move |_, _, cx| seen.borrow_mut().push(step_run(cx)));
                field.show(Some(0.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        for (direction, pause) in [(1.0, 0), (1.0, 900), (-1.0, 900), (1.0, 1100)] {
            window.executor().advance_clock(Duration::from_millis(pause));
            window.update(|window, cx| field.update(cx, |field, cx| field.step_by(direction, window, cx)));
        }
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.input.update(cx, |input, cx| input.set_value("7", window, cx));
                field.commit(window, cx);
                field.step_by(1.0, window, cx);
            });
            assert_eq!(step_run(cx), None, "only while it is said");
        });
        assert_eq!(*runs.borrow(), vec![Some(1), Some(1), Some(1), Some(2), None, Some(3)]);
    }

    /// A held arrow steps at once, again after a pause, then quickly, all in one run, until it is let go.
    #[gpui_kit::test]
    fn a_held_arrow_keeps_stepping(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { step: 1.0, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Level", spec, window, cx);
                field.on_change(move |value, _, cx| seen.borrow_mut().push((value, step_run(cx))));
                field.show(Some(0.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        let values = || sent.borrow().iter().map(|(value, _)| value.unwrap()).collect::<Vec<_>>();
        // Focused, so the arrows are shown (gone, they would be let go).
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.hold(1.0, window, cx);
            });
        });
        assert_eq!(values(), vec![1.0], "the first step on the press");
        window.executor().advance_clock(HOLD_DELAY - Duration::from_millis(1));
        window.run_until_parked();
        assert_eq!(values(), vec![1.0]);
        window.executor().advance_clock(Duration::from_millis(1) + HOLD_REPEAT * 2);
        window.run_until_parked();
        assert_eq!(values(), vec![1.0, 2.0, 3.0, 4.0]);
        window.update(|_, cx| field.update(cx, |field, _| field.release()));
        window.executor().advance_clock(HOLD_DELAY * 4);
        window.run_until_parked();
        assert_eq!(values(), vec![1.0, 2.0, 3.0, 4.0], "let go, it steps no more");
        assert!(sent.borrow().iter().all(|(_, run)| *run == sent.borrow()[0].1), "one run");
    }

    /// A number field takes digits; a minus only at the start and only where it goes below zero; one decimal sign
    /// only where it takes fractions.
    #[test]
    fn typing_takes_only_what_can_become_a_number() {
        let signed = NumberSpec { step: 0.1, ..NumberSpec::default() };
        let whole = NumberSpec { min: Some(0.0), step: 1.0, integer: true, ..NumberSpec::default() };
        for text_ in ["", "-", "\u{2212}", "-1", "1.", ",5", "-0,25", " 3 "] {
            assert!(typeable(text_, &signed), "{text_:?}");
        }
        for text_ in ["a", "1a", "1-", "--1", "1.2.3", "1,2.3", "1e3", "+1", "∞"] {
            assert!(!typeable(text_, &signed), "{text_:?}");
        }
        assert!(typeable("42", &whole));
        for text_ in ["-", "-1", "1.5", "1,"] {
            assert!(!typeable(text_, &whole), "{text_:?}");
        }
        let above_minus_one = NumberSpec { min: Some(-1.0), ..signed };
        assert!(typeable("-0.5", &above_minus_one));
    }

    /// A placeholder that shows a number gives it; one in words gives none.
    #[test]
    fn a_placeholder_may_stand_for_a_number() {
        assert_eq!(placeholder_number("100"), Some(100.0));
        assert_eq!(placeholder_number("±0"), Some(0.0));
        assert_eq!(placeholder_number("-0,5"), Some(-0.5));
        assert_eq!(placeholder_number("file end"), None);
        assert_eq!(placeholder_number(""), None);
    }

    /// Letters and signs the field does not take are not typed at all; an empty field steps from its placeholder.
    #[gpui_kit::test]
    fn a_number_field_takes_only_numbers_and_steps_from_its_placeholder(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(50.0), max: Some(150.0), step: 1.0, integer: true, optional: true };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Rate", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.configure(spec, Some("%".into()), "100".into(), window, cx);
                field.show(None, false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        window.update(|window, cx| {
            window.render_frame(cx);
            window.press("up", cx);
        });
        assert_eq!(*sent.borrow(), vec![Some(101.0)], "from the 100 shown, not from 0");
        window.update(|window, cx| {
            field.update(cx, |field, cx| field.input.update(cx, |input, cx| input.set_value("", window, cx)));
        });
        for key in ["8", "x", "-", ".", "0"] {
            window.update(|window, cx| {
                let mut stroke = gpui_kit::Keystroke::parse(key).unwrap();
                stroke.key_char = Some(key.to_owned());
                window.dispatch_keystroke(stroke, cx);
            });
        }
        let typed = window.update(|_, cx| field.read(cx).input.read(cx).value().to_string());
        assert_eq!(typed, "80", "no letter, minus or decimal sign in a whole number from 50");
    }

    /// An empty end field that says "file end" steps from the file's length; a value typed in or shown comes first.
    #[gpui_kit::test]
    fn an_empty_field_steps_from_what_it_stands_for(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(0.0), step: 0.1, optional: true, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("End", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.configure(spec, Some("s".into()), "file end".into(), window, cx);
                field.step_from(Some(12.5));
                field.show(None, false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.step_by(-1.0, window, cx)));
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.show(Some(3.0), false, window, cx);
                field.step_by(1.0, window, cx);
            })
        });
        assert_eq!(*sent.borrow(), vec![Some(12.4), Some(3.1)]);
    }
}
