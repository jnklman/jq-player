//! The rows the inspector's tabs are made of, as reusable pieces: groups, rows, the own mark, and rows of a select, a
//! switch, a number and a count.
//!
//! A tab builds [`FieldGroup`]s of [`FieldRow`]s and draws them with the tab's [`Rows`]: the panel's width (below
//! 352 px the label goes on top of the control), whether the cue is linked (the own marks), show mode (everything
//! disabled), how to write into the edited cues, and the field a notice reveals (briefly highlighted).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::Easing;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Bounds, Context, Div, ElementId, Entity, FontWeight,
    MouseButton, Pixels, Role, SharedString, TestSupportExt, Window, canvas, div, px, rgb,
};
use jq_show::{Cue, Repeat};

use super::edit::{CueEdit, Patch, Shared, patch, shared};
use crate::assets::Icon;
use crate::i18n::t;
use crate::options::{CountKind, count_kind, count_of};
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, space, text};
use crate::widgets::{
    Choice, NumberField, NumberSpec, SliderField, TextField, Tip, TipExt, Toggle, ToggleLook, icon,
    select_or, switch, toggle_group_with,
};

/// The width of the label column.
pub const LABEL_WIDTH: Pixels = px(112.0);
/// Below this width of the rows (without the padding beside them) the label goes on top.
pub const NARROW: Pixels = px(352.0);
/// How long a revealed row is highlighted.
const FLASH: Duration = Duration::from_millis(1400);

/// Writes a change into the edited cues; `live` while a slider is dragged. Safe from any listener
/// that is not the inspector body's own. It also reads the one cue's draft as it is now, for a view of its own (a
/// popover) that shows what the rows show.
#[derive(Clone)]
pub struct Setter(Rc<SetFn>, Rc<ReadFn>);

/// What a [`Setter`] calls: the change, whether it is live, the app.
type SetFn = dyn Fn(Patch, bool, &mut App);

/// What a [`Setter`] reads the edited cues with: it hands them on as the fields show them, none once the body is gone.
type ReadFn = dyn Fn(&App, &mut dyn FnMut(&[Cue]));

impl Setter {
    pub fn new(
        set: impl Fn(Patch, bool, &mut App) + 'static,
        read: impl Fn(&App, &mut dyn FnMut(&[Cue])) + 'static,
    ) -> Self {
        Self(Rc::new(set), Rc::new(read))
    }

    pub fn set(&self, change: Patch, live: bool, cx: &mut App) {
        (self.0)(change, live, cx);
    }

    /// Makes `slider` write what `write` makes of its value: while it is dragged only into what plays, where the drag ends
    /// into the show too. `round` gives the value a drag stands for; a typed number is taken as it is.
    pub fn slide(
        &self,
        slider: &mut SliderField,
        round: impl Fn(f64) -> f64 + Copy + 'static,
        write: impl Fn(f64) -> Patch + Clone + 'static,
        cx: &mut Context<SliderField>,
    ) {
        let (live, commit, typed) = (self.clone(), self.clone(), self.clone());
        let (write_live, write_commit) = (write.clone(), write.clone());
        slider.on_change(move |value, _, cx| live.set(write_live(round(value)), true, cx));
        slider.on_commit(move |value, _, cx| commit.set(write_commit(round(value)), false, cx));
        slider.on_number(move |value, _, cx| typed.set(write(value), false, cx), cx);
    }

    /// The one edited cue as the fields show it (its draft); `None` with several cues or once the body is gone.
    pub fn current(&self, cx: &App) -> Option<Cue> {
        let mut found = None;
        (self.1)(cx, &mut |cues| {
            if let [cue] = cues {
                found = Some(cue.clone());
            }
        });
        found
    }

    /// What `read` finds in the edited cues as the fields show them; `None` where they differ or are gone.
    pub fn shared<T: PartialEq>(&self, read: impl Fn(&Cue) -> T, cx: &App) -> Option<T> {
        let mut found = None;
        (self.1)(cx, &mut |cues| found = shared(cues, &read).and_then(Shared::shown));
        found
    }

    /// A control's change handler that writes the value it is given with `write`.
    pub fn write<T: 'static>(
        &self,
        write: impl Fn(&mut Cue, &T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let setter = self.clone();
        let write = Rc::new(write);
        move |value, _, cx| {
            let write = write.clone();
            setter.set(patch(move |cue| write(cue, &value)), false, cx);
        }
    }
}

/// A field a notice reveals, highlighted from `serial` on (a new serial replays the highlight).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reveal {
    pub field: &'static str,
    pub serial: usize,
}

/// How a [`count_row`] puts a count into a cue.
type WriteRepeat = dyn Fn(&mut Cue, Repeat);

/// Where each row with a `field` was drawn, for revealing it.
pub type Places = Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>;

/// What every row of a tab needs.
#[derive(Clone)]
pub struct Rows {
    /// Label on top (the rows are narrower than [`NARROW`]).
    pub narrow: bool,
    /// The cue is linked with others: fields it keeps for itself show the mark.
    pub linked: bool,
    /// Show mode: every control is disabled.
    pub locked: bool,
    pub setter: Setter,
    pub reveal: Option<Reveal>,
    pub places: Places,
    pub store: Entity<Store>,
}

impl Rows {
    /// Whether rows `width` wide put the label on top.
    pub fn narrow_at(width: Pixels) -> bool {
        width <= NARROW
    }
}

/// One field of the inspector: its label left, the control (with hints below it) right; in a narrow
/// panel the label goes on top. `sub` indents a field that depends on the one above it. Without a label the
/// control takes the whole row. A group of its label for accessibility clients.
pub struct FieldRow {
    label: Option<SharedString>,
    own: bool,
    sub: bool,
    field: Option<&'static str>,
    children: Vec<AnyElement>,
}

impl FieldRow {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: Some(label.into()), own: false, sub: false, field: None, children: Vec::new() }
    }

    /// Without a label: the control takes the whole row.
    pub fn bare() -> Self {
        Self { label: None, own: false, sub: false, field: None, children: Vec::new() }
    }

    /// A linked cue keeps this field for itself (see [`own_mark`]).
    pub fn own(mut self, own: bool) -> Self {
        self.own = own;
        self
    }

    /// Indented under the row it depends on.
    pub fn sub(mut self) -> Self {
        self.sub = true;
        self
    }

    /// The name a notice reveals it by.
    pub fn field(mut self, field: &'static str) -> Self {
        self.field = Some(field);
        self
    }

    /// `control` beside the row's last control, narrower where there is little room.
    pub fn beside(mut self, control: impl IntoElement) -> Self {
        let last = self.children.pop();
        let both = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(space(2.0))
            .children(last.map(|last| div().flex_none().child(last)))
            .child(control);
        self.children.push(both.into_any_element());
        self
    }

    /// The label (13 px, `fg_2`) in a 112 px column (`sub`: indented `space(3.5)`, the column that much narrower), the
    /// control beside it; a `ROW_LINE` under every row but the last. `name` tells it from the other rows, see
    /// [`render_rows`].
    fn render(self, name: &str, last: bool, rows: &Rows, cx: &App) -> AnyElement {
        let id = |part: &str| ElementId::Name(format!("field-{part}-{name}").into());
        let control = div()
            .id(id("control"))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(space(1.5))
            .children(self.children)
            .test_support();
        let label = self.label.clone().map(|label| {
            let column = if self.sub { LABEL_WIDTH - space(3.5) } else { LABEL_WIDTH };
            div()
                .id(id("label"))
                .flex_none()
                .when(!rows.narrow, |this| this.w(column).pt(space(1.5)))
                .text(text::arbitrary(13.0))
                .text_color(rgb(color::FG_2))
                .child(if self.own {
                    own_mark(label, rows.linked).into_any_element()
                } else {
                    label.into_any_element()
                })
                .test_support()
        });
        let place = self.field.map(|field| {
            let places = rows.places.clone();
            canvas(move |bounds, _, _| _ = places.borrow_mut().insert(field, bounds), |_, _, _, _| {})
                .absolute()
                .inset_0()
        });
        let has_label = label.is_some();
        let row = div()
            .id(id("row"))
            .role(Role::Group)
            .when_some(self.label, |this, label| this.aria_label(label))
            .relative()
            .flex()
            .items_start()
            .when(rows.narrow && has_label, |this| this.flex_col().items_stretch().gap_y(space(1.0)))
            .when(!rows.narrow, |this| this.gap_x(space(3.0)))
            .py(space(2.0))
            .when(self.sub, |this| this.pl(space(3.5)))
            .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
            .children(place)
            .children(label)
            .child(control);
        match rows.reveal.filter(|reveal| Some(reveal.field) == self.field) {
            Some(reveal) if !cx.reduce_motion() => row
                .with_animation(
                    ("flash", reveal.serial),
                    Animation::new(FLASH).with_easing(|progress| Easing::EaseOut.sample(progress)),
                    |row, done| row.bg(alpha(color::STOP_BG, 1.0 - done)),
                )
                .into_any_element(),
            _ => row.into_any_element(),
        }
    }
}

impl ParentElement for FieldRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Draws `fields` below each other. Each needs a name of its own, as elements with equal ids are a duplicate
/// accessibility node, which ends a debug build: its field or its label, and for a row with neither the title of its
/// `group` and which of such rows it is.
pub fn render_rows(
    fields: Vec<FieldRow>,
    group: Option<&SharedString>,
    rows: &Rows,
    cx: &App,
) -> Vec<AnyElement> {
    let count = fields.len();
    let mut nameless = 0;
    let draw = |(i, row): (usize, FieldRow)| {
        let name = row.field.map(SharedString::from).or(row.label.clone()).unwrap_or_else(|| {
            nameless += 1;
            format!("in-{}-{nameless}", group.cloned().unwrap_or_default()).into()
        });
        row.render(&name, i + 1 == count, rows, cx)
    };
    fields.into_iter().enumerate().map(draw).collect()
}

/// A titled group of rows in a tab, in the look of the settings' groups: the title (semibold `text::XS` in `fg_2`, a
/// `line` under it) with `aside` at its right (`muted_foreground`).
#[derive(Default)]
pub struct FieldGroup {
    title: Option<SharedString>,
    aside: Vec<AnyElement>,
    rows: Vec<FieldRow>,
}

impl FieldGroup {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: Some(title.into()), ..Self::default() }
    }

    /// Without a title.
    pub fn untitled() -> Self {
        Self::default()
    }

    pub fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside.push(aside.into_any_element());
        self
    }

    pub fn row(mut self, row: FieldRow) -> Self {
        self.rows.push(row);
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = FieldRow>) -> Self {
        self.rows.extend(rows);
        self
    }

    /// `first`: the tab's first group.
    pub fn render(self, first: bool, rows: &Rows, cx: &App) -> AnyElement {
        let name = self.title.clone();
        let title = self.title.map(|title| {
            let aside = (!self.aside.is_empty()).then(|| {
                div()
                    .ml_auto()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space(2.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .children(self.aside)
            });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(space(2.0))
                .gap_y(space(1.0))
                .border_b_1()
                .border_color(rgb(color::LINE))
                .pb(space(1.5))
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::FG_2))
                .child(title)
                .children(aside)
        });
        let drawn = render_rows(self.rows, name.as_ref(), rows, cx);
        div()
            .flex()
            .flex_col()
            .mt(if first { space(3.0) } else { space(4.0) })
            .children(title)
            .children(drawn)
            .into_any_element()
    }
}

/// A tab's groups, the first with less room above.
pub fn groups(groups: Vec<FieldGroup>, rows: &Rows, cx: &App) -> Vec<AnyElement> {
    groups.into_iter().enumerate().map(|(i, group)| group.render(i == 0, rows, cx)).collect()
}

/// A label followed by the mark of a field a linked cue keeps for itself: a 12 px mark in `dim` with its tooltip; only
/// while the cue is linked.
pub fn own_mark(label: SharedString, linked: bool) -> impl IntoElement {
    // (Free to shrink, or a long label would not wrap in its column.)
    let text = div().min_w_0().child(label.clone());
    div().flex().items_center().gap(space(1.0)).child(text).when(linked, |this| {
        this.child(
            div()
                .id(ElementId::Name(format!("own-mark-{label}").into()))
                .role(Role::Image)
                .aria_label(t!("inspector.own_mark"))
                .flex()
                .text_color(rgb(color::DIM))
                .child(icon(Icon::LinkSimpleBreak, px(12.0)))
                .with_tip(Tip::new(t!("inspector.own_mark"))),
        )
    })
}

/// A choice of the edited cues as a row; "mixed" when they differ. `key` tells the select apart.
pub fn select_row<T: Clone + PartialEq + 'static>(
    rows: &Rows,
    key: &'static str,
    label: impl Into<SharedString>,
    choices: Vec<Choice<T>>,
    value: Shared<T>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> FieldRow {
    let label: SharedString = label.into();
    let value = value.shown();
    let select = select_or(
        ElementId::Name(format!("select-{key}").into()),
        choices,
        value.as_ref(),
        t!("field.mixed").into(),
        rows.locked,
        label.clone(),
        on_change,
    );
    FieldRow::new(label).child(select)
}

/// A yes/no field of the edited cues as a row: a switch with a sentence (`text`), " (mixed)" when they differ. A click
/// on the sentence switches too.
#[allow(clippy::too_many_arguments)]
pub fn switch_row(
    rows: &Rows,
    key: &'static str,
    label: impl Into<SharedString>,
    sentence: impl Into<SharedString>,
    checked: Shared<bool>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label: SharedString = label.into();
    let line = switch_line(rows, key, label.clone(), sentence, checked, on_change, window, cx);
    FieldRow::new(label).child(line)
}

/// A switch with its sentence, the whole line a label around it: `name` is the switch's accessible name; " (mixed)"
/// when the cues differ.
#[allow(clippy::too_many_arguments)]
pub fn switch_line(
    rows: &Rows,
    key: &'static str,
    name: impl Into<SharedString>,
    sentence: impl Into<SharedString>,
    checked: Shared<bool>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mixed = checked.is_mixed();
    let on = checked == Shared::Same(true);
    let on_change = Rc::new(on_change);
    let locked = rows.locked;
    let toggle = on_change.clone();
    let control = switch(
        format!("switch-{key}"),
        on,
        false,
        name.into(),
        move |next, window, cx| {
            if !locked {
                toggle(next, window, cx)
            }
        },
        window,
        cx,
    )
    .disabled(locked);
    div()
        .id(ElementId::Name(format!("switch-row-{key}").into()))
        .flex()
        .min_h(space(8.0))
        .items_center()
        .gap(space(2.0))
        .text(text::arbitrary(13.0))
        .text_color(rgb(color::FG_2))
        .map(|this| if locked { this.cursor_not_allowed() } else { this.cursor_pointer() })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| {
            if !locked {
                on_change(!on, window, cx)
            }
        })
        .child(control)
        .child(sentence.into())
        .when(mixed, |this| {
            this.child(
                div()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(format!("({})", t!("field.mixed"))),
            )
        })
        .test_support()
        .into_any_element()
}

/// A row with a single-choice toggle group of `items`
/// named `name`, the group as wide as its items. `key` tells it apart.
#[allow(clippy::too_many_arguments)]
pub fn toggle_row<T: Copy + PartialEq + 'static>(
    rows: &Rows,
    key: &str,
    label: SharedString,
    name: SharedString,
    items: Vec<Toggle<T>>,
    value: Option<T>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let look = ToggleLook { small: true, disabled: rows.locked };
    let group = toggle_group_with(format!("toggle-{key}"), items, value, look, on_change, window, cx)
        .aria_label(name);
    FieldRow::new(label).child(div().flex().child(group))
}

/// The seconds a cue is first given that is to end by itself.
const DURATION: f64 = 30.0;

/// How long cues last that go on until they are stopped or for a number of seconds, which stands beside the choice; `read`
/// gives them and `slot` is where a cue keeps them. `key` tells it apart.
pub fn duration_control(
    edit: &CueEdit,
    rows: &Rows,
    key: &'static str,
    read: fn(&Cue) -> Option<f64>,
    slot: fn(&mut Cue) -> Option<&mut Option<f64>>,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label: SharedString = t!("field.duration").into();
    let ends = edit.value(|cue| read(cue).is_some()).shown();
    let items = vec![
        Toggle { value: false, label: t!("live_main.until_stopped").into() },
        Toggle { value: true, label: t!("live_main.fixed").into() },
    ];
    let setter = rows.setter.clone();
    let choose = move |ends: bool, _: &mut Window, cx: &mut App| {
        let change = move |cue: &mut Cue| {
            if let Some(secs) = slot(cue) {
                // Each cue keeps the time it has.
                *secs = ends.then(|| secs.unwrap_or(DURATION));
            }
        };
        setter.set(patch(change), false, cx);
    };
    let look = ToggleLook { small: true, disabled: rows.locked };
    let toggles = toggle_group_with(key, items, ends, look, choose, window, cx).aria_label(label.clone());
    let number = (ends == Some(true)).then(|| {
        let number = NumberRow {
            unit: Some("s".into()),
            step: 1.0,
            min: Some(0.1),
            ..NumberRow::new(key, t!("live_main.duration_secs"))
        };
        let write = move |cue: &mut Cue, secs: Option<f64>| {
            if let (Some(slot), Some(secs)) = (slot(cue), secs) {
                *slot = Some(secs);
            }
        };
        number_control(rows, number, edit.value(read), write, window, cx)
    });
    // As tall as the number field even without it, so the row keeps its height when the field comes and goes.
    FieldRow::new(label).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_h(space(8.0))
            .gap(space(2.0))
            .child(toggles)
            .children(number),
    )
}

/// A number field's settings in a [`number_row`] or [`number_control`].
#[derive(Clone)]
pub struct NumberRow {
    /// Tells it apart from the other number fields.
    pub key: SharedString,
    /// The row's label and the field's accessible name.
    pub label: SharedString,
    pub unit: Option<SharedString>,
    pub step: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub integer: bool,
    /// Empty means `None` (the placeholder says what that stands for).
    pub optional: bool,
    pub placeholder: SharedString,
    /// Where a step from the empty field starts when the placeholder says it in words ([`NumberField::step_from`]).
    pub origin: Option<f64>,
    /// 112 px.
    pub width: Pixels,
}

impl NumberRow {
    pub fn new(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            unit: None,
            step: 0.1,
            min: None,
            max: None,
            integer: false,
            optional: false,
            placeholder: SharedString::default(),
            origin: None,
            width: space(28.0),
        }
    }

    /// Within `range`, both ends included.
    pub fn within(self, range: RangeInclusive<f64>) -> Self {
        let (min, max) = range.into_inner();
        Self { min: Some(min), max: Some(max), ..self }
    }
}

/// A [`number_control`] as a row.
pub fn number_row(
    rows: &Rows,
    row: NumberRow,
    value: Shared<Option<f64>>,
    write: impl Fn(&mut Cue, Option<f64>) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label = row.label.clone();
    FieldRow::new(label).child(number_control(rows, row, value, write, window, cx))
}

/// A number field of the edited cues; "mixed" (empty) when they differ, and an empty mixed field keeps each cue's
/// value: `write` gets `None` only from an optional one. The field lives as long as the inspector's body draws it.
pub fn number_control(
    rows: &Rows,
    row: NumberRow,
    value: Shared<Option<f64>>,
    write: impl Fn(&mut Cue, Option<f64>) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let mixed = value.is_mixed();
    let optional = row.optional;
    let spec = NumberSpec {
        min: row.min,
        max: row.max,
        step: row.step,
        integer: row.integer,
        optional: optional || mixed,
    };
    let placeholder = if mixed { t!("field.mixed").into() } else { row.placeholder };
    let setter = rows.setter.clone();
    let write = Rc::new(write);
    let field = number_field(&format!("number-{}", row.key), row.label, window, cx);
    field.update(cx, |field, cx| {
        field.on_change(move |number, _, cx| {
            // Mixed fields left empty keep each cue's value.
            if number.is_some() || optional {
                let write = write.clone();
                setter.set(patch(move |cue| write(cue, number)), false, cx);
            }
        });
        field.configure(spec, row.unit, placeholder, window, cx);
        field.step_from(row.origin);
        field.show(value.shown().flatten(), rows.locked, window, cx);
    });
    div().w(row.width).child(field)
}

/// The number field `key` names, kept with the element tree (made the first time it is drawn).
pub fn number_field(key: &str, name: SharedString, window: &mut Window, cx: &mut App) -> Entity<NumberField> {
    let field = window.use_keyed_state(ElementId::Name(key.to_owned().into()), cx, |window, cx| {
        NumberField::new(name.clone(), NumberSpec { step: 1.0, ..NumberSpec::default() }, window, cx)
    });
    field.update(cx, |field, cx| field.set_name(name, cx));
    field
}

/// The text field `key` names, kept with the element tree (made the first time it is drawn).
pub fn text_field(key: &str, name: SharedString, window: &mut Window, cx: &mut App) -> Entity<TextField> {
    let field = window.use_keyed_state(ElementId::Name(key.to_owned().into()), cx, |window, cx| {
        TextField::new(name.clone(), window, cx)
    });
    field.update(cx, |field, cx| field.set_name(name, cx));
    field
}

/// The kind all `cues` share of the count `read` gives; `None` when they differ.
pub fn shared_kind(cues: &[Cue], read: &dyn Fn(&Cue) -> Repeat) -> Option<CountKind> {
    let kinds: HashSet<CountKind> = cues.iter().map(|cue| count_kind(read(cue))).collect();
    (kinds.len() == 1).then(|| kinds.into_iter().next()).flatten()
}

/// A count of the edited cues (loop passes, repeat GOs) as a row: off, a number or endless, as
/// segments, with the number next to them while it is a number of times (`unit` after it: "×",
/// "GOs"). Choosing a kind keeps each cue's number where it is one already.
#[allow(clippy::too_many_arguments)]
pub fn count_row(
    rows: &Rows,
    edit: &CueEdit,
    key: &'static str,
    label: impl Into<SharedString>,
    options: Vec<Toggle<CountKind>>,
    unit: impl Into<SharedString>,
    disabled: bool,
    tip: Option<SharedString>,
    read: impl Fn(&Cue) -> Repeat + 'static,
    write: impl Fn(&mut Cue, Repeat) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label: SharedString = label.into();
    let read: Rc<dyn Fn(&Cue) -> Repeat> = Rc::new(read);
    let write: Rc<WriteRepeat> = Rc::new(write);
    let kind = shared_kind(edit.cues(), read.as_ref());
    let value = edit.value(|cue| read(cue));
    let setter = rows.setter.clone();
    let choose = {
        let (read, write) = (read.clone(), write.clone());
        move |next: Option<CountKind>, _: &mut Window, cx: &mut App| {
            let Some(next) = next else {
                return;
            };
            let (read, write) = (read.clone(), write.clone());
            setter.set(patch(move |cue| write(cue, count_of(next, read(cue)))), false, cx);
        }
    };
    let items =
        options.into_iter().map(|toggle| Toggle { value: Some(toggle.value), label: toggle.label }).collect();
    let look = ToggleLook { small: true, disabled: disabled || rows.locked };
    let group = toggle_group_with(format!("count-{key}"), items, Some(kind), look, choose, window, cx)
        .aria_label(label.clone());
    let group = div()
        .id(ElementId::Name(format!("count-tip-{key}").into()))
        .flex()
        .child(group)
        .when_some(tip, |this, tip| this.with_tip(Tip::new(tip)));
    let number = (kind == Some(CountKind::Times) && !disabled).then(|| {
        let number = NumberRow {
            unit: Some(unit.into()),
            step: 1.0,
            min: Some(2.0),
            integer: true,
            ..NumberRow::new(format!("count-{key}"), t!("count.number", label = label))
        };
        let times = match value {
            Shared::Same(Repeat::Times(times)) => Shared::Same(Some(f64::from(times))),
            _ => Shared::Mixed,
        };
        let write = move |cue: &mut Cue, count: Option<f64>| {
            if let Some(count) = count {
                write(cue, Repeat::Times(count.max(2.0) as u32));
            }
        };
        number_control(rows, number, times, write, window, cx)
    });
    // As tall as the number field even without it, so the row keeps its height when the field comes and goes.
    FieldRow::new(label.clone()).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_h(space(8.0))
            .gap(space(2.0))
            .child(group)
            .children(number),
    )
}
