//! Buttons, the switch and the toggle group. Buttons are [`Button`]s (gpui-base's: focus, keyboard, disabled state,
//! accessibility; drawn as gpui-component's, with the app's focus ring [`focus_ring`]), in the app's colours and boxes;
//! they report clicks, what a click does is the caller's. A press on a button is marked handled (`prevent_default`; a
//! disabled one stops it), so a draggable area around it (the header) does not move the window. An enabled control
//! shows the pointer cursor; a disabled one has the one disabled look of [`crate::theme::DISABLED`] ([`Button`] draws
//! it for buttons). The switch and the toggle group animate a change with gpui-base's value transitions.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::TestSupportExt;
use gpui_kit::base::animation::Lerp;
use gpui_kit::base::{
    Easing, MotionStatus, Switch as BaseSwitch, Toggle as BaseToggle, ToggleGroup as BaseToggleGroup,
    Transition, transition, transition_with_status,
};
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Corners, Div, Edges, ElementId, FocusHandle, FontWeight, Keystroke,
    MouseButton, Pixels, Rgba, SharedString, Stateful, Window, canvas, div, px, rgb, transparent_black,
};

use super::{Button, Colors, Layered, icon, layered, reveal_focus};
use crate::assets::Icon;
use crate::theme::{DISABLED, StyleExt, color, radius, space, text};

/// 200 ms (switch, the mode toggle's indicator).
const DURATION_200: Duration = Duration::from_millis(200);
/// The app's ease-in-out, `cubic-bezier(0.4, 0, 0.2, 1)`: the default easing of its transitions.
pub(super) const EASE_IN_OUT: Easing = Easing::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.2, y2: 1.0 };
/// The app's ease-out, `cubic-bezier(0, 0, 0.2, 1)`.
const EASE_OUT: Easing = Easing::CubicBezier { x1: 0.0, y1: 0.0, x2: 0.2, y2: 1.0 };

/// Marks a press as handled by a control and gives it the pointer cursor (see the module documentation).
pub(super) fn clickable<E: InteractiveElement + Styled>(element: E) -> E {
    element.cursor_pointer().on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// Has a button of the transport act as it is pressed, by the mouse or a finger, instead of when it is let go: GO comes at
/// the moment meant, and also when the pointer slips off. Its `on_click` goes on with [`by_key`] alone.
pub fn acts_on_press<E: InteractiveElement>(
    element: E,
    enabled: bool,
    act: impl Fn(&mut App) + Clone + 'static,
) -> E {
    if !enabled {
        return element;
    }
    let pressed = act.clone();
    element
        .on_mouse_down(MouseButton::Left, move |_, _, cx| pressed(cx))
        // Also while other fingers hold buttons of the soundboard.
        .touch_press(false)
        .on_touch_press(move |_, _, cx| act(cx))
}

/// Whether a click was made by the keys or an accessibility client, not by a press that has acted already (see
/// [`acts_on_press`]).
pub fn by_key(click: &ClickEvent) -> bool {
    matches!(click, ClickEvent::Keyboard(_))
}

/// A button as the caller draws it: no fill, border or padding of its own and the height of its content, text and icons
/// in `foreground` (also while hovered and pressed), on `hover` under the pointer. [`Button`] lays out the children in
/// a centred row with its own gap: give it one child.
pub fn button(id: impl Into<ElementId>, foreground: u32, hover: Option<u32>) -> Button {
    let hover = hover.map_or(transparent_black(), |hover| rgb(hover).into());
    Button::new(id)
        .custom(Colors::new().foreground(rgb(foreground).into()).hover(hover).active(hover))
        .h_auto()
        .p_0()
        .text_size(text::SM.size)
        .line_height(text::SM.line)
        .cursor_pointer()
}

/// A small icon button (undo, redo, save in the header): its icon `muted_foreground`, `fg` on a `hover` surface while
/// hovered; disabled as every button. `icon_size`: 1.2 em of the 14 px text, or 16 px.
pub fn icon_button(id: impl Into<ElementId>, glyph: Icon, icon_size: f32, enabled: bool) -> Button {
    // The icon's colour follows the hover through a group: the button's own hover colour would fall back to
    // its resting one while pressed. The group's element has an id, so its hover is known while the icon (which
    // takes its colour then) is laid out, not only once painted.
    let group = SharedString::from("icon-button");
    button(id, color::MUTED_FOREGROUND, Some(color::HOVER))
        .group(group.clone())
        .size(space(6.0))
        .rounded(radius::MD)
        .disabled(!enabled)
        .child(
            div()
                .id("icon")
                .text_color(rgb(color::MUTED_FOREGROUND))
                .when(enabled, |this| this.group_hover(group, |style| style.text_color(rgb(color::FG))))
                .child(icon(glyph, px(icon_size))),
        )
}

/// A round button with text (the stopwatches): at least `space(7)` high, bordered in `input` on `secondary`, `accent`
/// while hovered. [`pill_button`] is the one with only an icon.
pub fn pill(id: impl Into<ElementId>, foreground: u32) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                // Also the border, which the hover keeps.
                .color(rgb(color::INPUT).into())
                .foreground(rgb(foreground).into())
                .hover(rgb(color::ACCENT).into())
                .active(rgb(color::ACCENT).into()),
        )
        .h_auto()
        .min_h(space(7.0))
        .p_0()
        .rounded(radius::FULL)
        .border_1()
        .border_color(rgb(color::INPUT))
        .bg(rgb(color::SECONDARY))
        .cursor_pointer()
}

/// A round bordered icon button (settings, layout menu): a [`pill`] in `fg`, with a 16 px icon.
pub fn pill_button(id: impl Into<ElementId>, glyph: Icon) -> Button {
    pill(id, color::FG).size(space(7.0)).child(icon(glyph, px(16.0)))
}

/// The app's plain grey button, bordered in `input` on `secondary`, `accent` while hovered; with only an icon see
/// [`outline_icon`]. Disabled at [`DISABLED`] (drawn by [`Button`]). Its icons are 1.2 em. What it says is given with
/// [`Button::labelled`] or [`Button::small`], anything else as one [`outline_content`].
pub fn outline(id: impl Into<ElementId>, enabled: bool) -> Button {
    outline_in(id, enabled, color::FOREGROUND)
}

/// [`outline`] with its text and icons in `foreground`.
fn outline_in(id: impl Into<ElementId>, enabled: bool, foreground: u32) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                .color(rgb(color::INPUT).into())
                .foreground(rgb(foreground).into())
                .hover(rgb(color::ACCENT).into())
                .active(rgb(color::ACCENT).into()),
        )
        .h_auto()
        .min_h(space(8.0))
        .px(space(3.0))
        .py_0()
        .gap(space(1.5))
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::INPUT))
        .bg(rgb(color::SECONDARY))
        .font_weight(FontWeight::NORMAL)
        .disabled(!enabled)
        .cursor_pointer()
}

/// The destructive button: an [`outline`] button with its text in `destructive`.
pub fn destructive(id: impl Into<ElementId>, enabled: bool) -> Button {
    outline_in(id, enabled, color::DESTRUCTIVE)
}

/// The ghost button: no fill or edge, `muted_foreground`, `foreground` on `accent` while hovered; disabled at
/// [`DISABLED`]. Its size comes with what it shows: [`Button::labelled`], [`Button::small`], [`Button::with_icon`] or
/// [`Button::with_small_icon`]; else the caller gives the size and one child (see [`outline_content`]).
pub fn ghost(id: impl Into<ElementId>, enabled: bool) -> Button {
    ghost_with(id, enabled, color::MUTED_FOREGROUND)
}

/// A [`ghost`] button resting in `foreground` instead (e.g. `primary`, `stop_soft`).
pub fn ghost_with(id: impl Into<ElementId>, enabled: bool, foreground: u32) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                .color(transparent_black())
                .foreground(rgb(foreground).into())
                .hover(rgb(color::ACCENT).into())
                .active(rgb(color::ACCENT).into())
                .hover_foreground(rgb(color::FOREGROUND).into()),
        )
        .h_auto()
        .p_0()
        .rounded(radius::LG)
        .font_weight(FontWeight::NORMAL)
        .disabled(!enabled)
        .cursor_pointer()
}

/// The primary button: semibold `primary_foreground` on `primary` (85 % while hovered); its size
/// comes with what it shows, as a [`ghost`] button's.
pub fn primary(id: impl Into<ElementId>) -> Button {
    filled(id, color::PRIMARY, color::PRIMARY_FOREGROUND)
}

/// [`primary`] in another colour: `foreground` on `fill`.
pub fn filled(id: impl Into<ElementId>, fill: u32, foreground: u32) -> Button {
    let hover = crate::theme::alpha(fill, 0.85);
    Button::new(id)
        .custom(
            Colors::new()
                .color(rgb(fill).into())
                .foreground(rgb(foreground).into())
                .hover(hover)
                .active(hover),
        )
        .h_auto()
        .p_0()
        .rounded(radius::LG)
        // A custom variant rests at 20 % of its colour: the fill at rest is set here.
        .bg(rgb(fill))
        .text_color(rgb(foreground))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
}

/// A link-like button without padding: `label` in `primary` at `size`, underlined while hovered; disabled at
/// [`DISABLED`].
pub fn link(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    size: text::Size,
    enabled: bool,
) -> Button {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    button(ElementId::Name(id.clone()), color::PRIMARY, None)
        .group(id.clone())
        .rounded(radius::XS)
        .accessibility_label(label.clone())
        .disabled(!enabled)
        .child(
            div()
                .id(ElementId::Name(format!("{id}-label").into()))
                .text(size)
                .when(enabled, |this| this.group_hover(id, |style| style.underline()))
                .child(label),
        )
}

/// What an [`outline`] button shows: 13 px text and icons in a row. [`Button`] lays out its children in a row of its
/// own with [`text::SM`] and a `space(2)` gap, which the button's style does not reach, so the content brings its size
/// and gap along: give the button this one child.
pub fn outline_content() -> Div {
    div().flex().items_center().gap(space(1.5)).text_size(px(13.0)).line_height(px(13.0 * 1.5))
}

/// What a [`clear_outline`] button shows: [`text::XS`] in a row (see [`outline_content`]).
pub fn clear_outline_content() -> Div {
    div().flex().items_center().gap(space(1.0)).text(text::XS)
}

/// [`outline`] on no fill of its own, `hover` while hovered (the running cues' buttons): text and icons in
/// `foreground`, the edge in `border`; the caller gives the padding and weight, and the content in one
/// [`clear_outline_content`].
pub fn clear_outline(id: impl Into<ElementId>, foreground: u32, border: u32, enabled: bool) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                // Also the border, which the hover keeps.
                .color(rgb(border).into())
                .foreground(rgb(foreground).into())
                .hover(rgb(color::HOVER).into())
                .active(rgb(color::HOVER).into()),
        )
        .h_auto()
        .min_h(space(8.0))
        .py_0()
        .gap(space(1.5))
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(border))
        .bg(transparent_black())
        .text_color(rgb(foreground))
        .font_weight(FontWeight::NORMAL)
        .disabled(!enabled)
        .cursor_pointer()
}

/// [`outline`] with only an icon: 32 px square, the icon 1.2 em of [`text::BASE`].
pub fn outline_icon(id: impl Into<ElementId>, glyph: Icon, enabled: bool) -> Button {
    outline(id, enabled).size(space(8.0)).p_0().child(icon(glyph, px(19.2)))
}

/// A button of a button group: the buttons share their borders, only the group's outer corners are rounded. `at` of
/// `count`.
pub fn grouped(button: Button, at: usize, count: usize) -> Button {
    let square = px(0.0);
    button
        .when(at > 0, |this| this.rounded_l(square).border_l(square))
        .when(at + 1 < count, |this| this.rounded_r(square))
}

/// Buttons sharing their borders ([`grouped`]), painted in a layer so that each one's focus ring is drawn above its
/// neighbours ([`layered`]).
pub fn button_group(buttons: Vec<AnyElement>) -> Layered {
    layered(div().flex().items_stretch().children(buttons))
}

/// A transition over `duration` with the app's default easing ([`EASE_IN_OUT`]).
pub fn eased(duration: Duration) -> Transition {
    Transition::new(duration).easing(EASE_IN_OUT)
}

/// A colour transition (150 ms, [`EASE_IN_OUT`]): the colour shown on the way to `target`, kept by `id`.
pub fn colour_transition(id: ElementId, target: Rgba, window: &mut Window, cx: &mut App) -> Rgba {
    transition((id, "colour"), Paint(target), eased(Duration::from_millis(150)), window, cx).0
}

/// A colour that transitions in sRGB, as CSS mixes them.
#[derive(Clone, PartialEq)]
struct Paint(Rgba);

impl Lerp for Paint {
    fn lerp(&self, target: &Self, progress: f32) -> Self {
        let (from, to) = (self.0, target.0);
        Paint(Rgba {
            r: from.r.lerp(&to.r, progress),
            g: from.g.lerp(&to.g, progress),
            b: from.b.lerp(&to.b, progress),
            a: from.a.lerp(&to.a, progress),
        })
    }
}

/// The app's one keyboard focus ring: 2 px in `ring`, `offset` px outside the border box (as a rule 1 px; −2 px draws
/// it inside), on a box with `corners` and a border of `border` (an absolute child sits inside the border, so the ring
/// reaches past it). A rounded corner rounds the ring with it, a square one leaves it square. Every control draws this
/// one while [`focus_visible`] (buttons: [`super::Button`]).
pub(super) fn focus_ring(corners: Corners<Pixels>, border: Edges<Pixels>, offset: f32) -> Div {
    let corners = ring_corners(corners, offset);
    ring_frame(border, offset)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_br(corners.bottom_right)
        .rounded_bl(corners.bottom_left)
        .border_2()
        .border_color(rgb(color::RING))
}

/// The box [`focus_ring`] covers, without its look: `offset` px outside a border of `border`.
pub(super) fn ring_frame(border: Edges<Pixels>, offset: f32) -> Div {
    let reach = px(2.0 + offset);
    div()
        .absolute()
        .top(-(reach + border.top))
        .bottom(-(reach + border.bottom))
        .left(-(reach + border.left))
        .right(-(reach + border.right))
}

/// The corners of [`focus_ring`] around a box with `corners`: a rounded one grows with the ring, a square one stays.
pub(super) fn ring_corners(corners: Corners<Pixels>, offset: f32) -> Corners<Pixels> {
    let reach = px(2.0 + offset);
    let round =
        |radius: Pixels| if radius > Pixels::ZERO { (radius + reach).max(Pixels::ZERO) } else { radius };
    Corners {
        top_left: round(corners.top_left),
        top_right: round(corners.top_right),
        bottom_right: round(corners.bottom_right),
        bottom_left: round(corners.bottom_left),
    }
}

/// What a disabled control whose parts are drawn over each other (a thumb on its track, text on a filled button) lays
/// over itself to fade ([`DISABLED`]): the surface it sits on at the rest of the alpha, over its border box with
/// `corners` and `border` (as [`focus_ring`]). GPUI's `opacity` fades each part on its own, so a part under another
/// would shine through it; covering the control with its surface fades it as one layer, exactly where that surface is
/// `panel`, which is what panels, dialogs and popovers are (`card`). A control of one layer (text and icons on nothing,
/// a single box) takes `opacity`.
///
/// Painted in a layer of its own ([`layered`]): GPUI paints a box's border after its children, so a child would lie
/// under the border and leave it at full strength. A layer is drawn above what is painted after it only inside another
/// one (the scene inserts nested layers when the outermost ends, in the order they began; an outermost one goes in at
/// once), so a control with a border must itself be painted in a layer ([`layered`]) for the scrim to cover it.
pub(crate) fn scrim(corners: Corners<Pixels>, border: Edges<Pixels>) -> super::Layered {
    super::layered(
        div()
            .absolute()
            .top(-border.top)
            .bottom(-border.bottom)
            .left(-border.left)
            .right(-border.right)
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
            .rounded_br(corners.bottom_right)
            .rounded_bl(corners.bottom_left)
            .bg(crate::theme::alpha(color::PANEL, 1.0 - DISABLED)),
    )
}

/// [`focus_ring`] around a box with `radius` corners and no border.
pub fn focus_outline(radius: Pixels, offset: f32) -> Div {
    focus_ring(Corners::all(radius), Edges::default(), offset)
}

/// [`focus_ring`] around a box with `radius` corners and a 1 px border (`border`).
pub(super) fn focus_outline_bordered(radius: Pixels, offset: f32) -> Div {
    focus_ring(Corners::all(radius), Edges::all(px(1.0)), offset)
}

/// Whether the last key press or pointer press was a key press (`:focus-visible`'s modality): unlike GPUI's own
/// (`Window::last_input_was_keyboard`), moving the pointer keeps it, as in the browser, so a ring stays put while the
/// mouse moves. The main view records key presses ([`track_input`]) and pointer presses ([`pointer_pressed`]) for the
/// buttons, which are built without the window.
#[derive(Clone, Copy, Default)]
struct KeyboardInput(bool);

impl gpui_kit::Global for KeyboardInput {}

/// Records a key press, for [`keyboard_input`]; the main view calls it first thing each frame.
pub fn track_input(window: &Window, cx: &mut App) {
    if window.last_input_was_keyboard() && !keyboard_input(cx) {
        cx.set_global(KeyboardInput(true));
    }
}

/// Whether the last key pressed was Tab, for [`field_focus_visible`].
#[derive(Clone, Copy, Default)]
struct TabPressed(bool);

impl gpui_kit::Global for TabPressed {}

/// Records which key was pressed, before it does anything (the windows intercept every key for it).
pub fn key_pressed(keystroke: &Keystroke, cx: &mut App) {
    let tab = keystroke.key == "tab";
    if cx.default_global::<TabPressed>().0 != tab {
        cx.set_global(TabPressed(tab));
    }
}

/// Records a pointer press, for [`keyboard_input`]: the rings go until the next key press.
pub fn pointer_pressed(window: &mut Window, cx: &mut App) {
    if keyboard_input(cx) {
        cx.set_global(KeyboardInput(false));
        window.refresh();
    }
}

/// Whether a focused control shows its ring (`:focus-visible`): only after keyboard input, kept while the pointer
/// moves, gone after a press (a click, or a dialog taking the focus on a click, shows none).
pub fn keyboard_input(cx: &App) -> bool {
    cx.try_global::<KeyboardInput>().is_some_and(|input| input.0)
}

/// Whether `focus` shows the focus ring: focused, and the last press came from the keyboard (`:focus-visible`).
pub fn focus_visible(focus: &FocusHandle, window: &Window, cx: &App) -> bool {
    focus.is_focused(window) && keyboard_input(cx)
}

/// Whether a text field shows its focus ring: only where Tab brought the focus, not a click, a shortcut that focuses it
/// or a dialog it is in (the caret says enough there). Unlike a button's ([`keyboard_input`]), decided when the field
/// gets the focus and kept while it has it: typing into a field does not change it. `key` names the field (its input
/// state), so the decision lives with it.
pub fn field_focus_visible(key: ElementId, focus: &FocusHandle, window: &mut Window, cx: &mut App) -> bool {
    let came_by_tab = window.use_keyed_state(key, cx, |_, _| None::<bool>);
    let focused = focus.is_focused(window);
    let tabbed = keyboard_input(cx) && cx.try_global::<TabPressed>().is_some_and(|tab| tab.0);
    came_by_tab.update(cx, |came, _| {
        *came = match (focused, *came) {
            (false, _) => None,
            (true, None) => Some(tabbed),
            (true, kept) => kept,
        };
        *came == Some(true)
    })
}

/// A focus handle that lives with the element `key` names.
pub fn focus_handle(key: String, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(ElementId::Name(key.into()), cx, |_, cx| cx.focus_handle()).read(cx).clone()
}

/// The switch: a 16 × 28 px pill, green when on; `failed` turns the off track red (keep awake); disabled
/// ([`Switch::disabled`]) faded to [`DISABLED`]. A change slides the thumb and fades the colours (200 ms,
/// [`EASE_IN_OUT`]); `id` keeps the transitions between frames.
///
/// gpui-base's `Switch` gives it its role, state, name (`label`) and keyboard: a Tab stop, Enter switches; Space is GO
/// (`keys`). A click does not take the focus and is not passed on, so a label around it may switch on a click of its
/// own. Not gpui-component's `Switch`: its thumb has one colour (ours turns from muted to the track's foreground),
/// moves on a spring and its track changes colour at once.
pub fn switch(
    id: impl Into<SharedString>,
    checked: bool,
    failed: bool,
    label: SharedString,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Switch {
    let id: SharedString = id.into();
    let track = match (checked, failed) {
        (true, _) => color::GO,
        (false, true) => color::STOP,
        (false, false) => color::LINE_STRONG,
    };
    let (thumb, offset) = if checked { (color::GO_FG, 12.0) } else { (color::MUTED_FOREGROUND, 0.0) };
    let key = ElementId::Name(id.clone());
    let track = transition((key.clone(), "track"), Paint(rgb(track)), eased(DURATION_200), window, cx);
    let thumb = transition((key.clone(), "thumb"), Paint(rgb(thumb)), eased(DURATION_200), window, cx);
    let offset = transition((key, "offset"), px(offset), eased(DURATION_200), window, cx);
    let focus = focus_handle(format!("{id}-focus"), window, cx);
    let ring = focus_visible(&focus, window, cx);
    let switch = BaseSwitch::new(id)
        .checked(checked)
        .accessibility_label(label)
        .track_focus(&focus)
        .on_change(move |next, _, window, cx| {
            on_change(next, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(space(4.0))
        .w(space(7.0))
        .p(space(0.5))
        .rounded(radius::FULL)
        .cursor_pointer()
        .bg(track.0)
        .child(div().size(space(3.0)).rounded(radius::FULL).bg(thumb.0).ml(offset))
        .when(ring, |this| this.child(focus_outline(radius::FULL, 1.0)));
    Switch { focus, base: switch }
}

/// A [`switch`] with its label beside it (13 px, `fg_2`), for a setting that is on or off; a click on the label switches
/// too. What is ticked in a list is a `checkbox`. The switch has `id`, the line around it `{id}-row`.
pub fn switch_field(
    id: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    label: impl Into<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label: SharedString = label.into();
    switch_field_named(id, checked, disabled, label.clone(), label, on_change, window, cx)
}

/// A [`switch_field`] whose accessible name is `name`, where the label alone does not say what it belongs to.
#[allow(clippy::too_many_arguments)]
pub fn switch_field_named(
    id: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    name: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id: SharedString = id.into();
    let row = ElementId::Name(format!("{id}-row").into());
    let on_change = Rc::new(on_change);
    let toggle = on_change.clone();
    let control =
        switch(id, checked, false, name.into(), move |on, window, cx| toggle(on, window, cx), window, cx)
            .disabled(disabled);
    div()
        .id(row)
        .flex()
        .items_center()
        .gap(space(2.0))
        .text_size(px(13.0))
        .line_height(px(13.0 * 20.0 / 14.0))
        .text_color(rgb(color::FG_2))
        .map(|this| if disabled { this.cursor_not_allowed() } else { this.cursor_pointer() })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when(!disabled, |this| this.on_click(move |_, window, cx| on_change(!checked, window, cx)))
        .child(control)
        .child(div().min_w_0().child(label.into()))
        .test_support()
        .into_any_element()
}

/// The element of [`switch`]: gpui-base's, scrolled into view when it gets the focus ([`reveal_focus`]).
#[derive(IntoElement)]
pub struct Switch {
    focus: FocusHandle,
    base: BaseSwitch,
}

impl Switch {
    /// Not switched by a click or key, faded with the not-allowed cursor.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.base = self.base.disabled(disabled).when(disabled, |this| {
            this.cursor_not_allowed().child(scrim(Corners::all(radius::FULL), Edges::default()))
        });
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        reveal_focus(&self.focus, self.base)
    }
}

/// A toggle's label: 13 px on the inherited [`text::SM`] line height (1.43, its ratio of 20 to 14 px); `small`:
/// [`text::XS`].
fn label(small: bool) -> Div {
    if small { div().text(text::XS) } else { div().text_size(px(13.0)).line_height(px(13.0 * 20.0 / 14.0)) }
}

/// The key context of a row of choices (a toggle group, tabs) in which one has the focus: the window leaves it the keys of
/// [`row_keeps`].
pub const ROW: &str = "ChoiceRow";

/// Whether a row of choices takes `key`, pressed without a modifier.
pub fn row_keeps(key: &str) -> bool {
    matches!(key, "left" | "right" | "home" | "end")
}

/// An item of a [`toggle_group`].
pub struct Toggle<T> {
    pub value: T,
    pub label: SharedString,
}

/// What a toggle group keeps between frames: where its items were drawn (for the sliding highlight), which one the
/// pointer is over, and the items' focus.
#[derive(Default)]
struct GroupState {
    /// The group's inner box, the frame of its absolute children.
    frame: Bounds<Pixels>,
    items: Vec<Bounds<Pixels>>,
    /// The item under the pointer. Kept here rather than as a hover style: GPUI updates an element's hover only
    /// while it has one, so the item that became chosen (no hover look) would keep a stale hover for when it is
    /// no longer chosen.
    hovered: Option<usize>,
    focus: Vec<FocusHandle>,
}

/// A single-choice toggle group: a bordered row of items, the chosen one on `mode` in semibold. Each item keeps the
/// width of its semibold label, so choosing does not shift the row. A change slides the highlight to the new item
/// (200 ms, [`EASE_OUT`]); not on the first frame.
///
/// gpui-base's `ToggleGroup` and `Toggle` give it roles, the pressed state and the keyboard: the chosen item is the
/// group's Tab stop, the left and right arrows move the focus between the items (round), Home and End to the first and
/// last, Enter chooses the focused one; Space is GO (`keys`). A click does not take the focus. Not gpui-component's
/// `ToggleGroup`: it has no sliding highlight to put beneath its items, hovering an item fills it, and choosing the
/// chosen item again unchecks it.
pub fn toggle_group<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    items: Vec<Toggle<T>>,
    value: T,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    toggle_group_with(id, items, Some(value), ToggleLook::default(), on_change, window, cx)
}

/// How a [`toggle_group_with`] looks: small (items `space(7)` high in [`text::XS`]), disabled (faded to [`DISABLED`],
/// its items inert: no Tab stop, nothing chosen).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToggleLook {
    pub small: bool,
    pub disabled: bool,
}

/// A [`toggle_group`] in `look`, where `value` may be none of the items (several cues of differing kinds: none is
/// chosen, the first item is the Tab stop).
pub fn toggle_group_with<T: Copy + PartialEq + 'static>(
    id: impl Into<SharedString>,
    items: Vec<Toggle<T>>,
    value: Option<T>,
    look: ToggleLook,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let on_change = Rc::new(on_change);
    let count = items.len();
    let picked = items.iter().position(|item| Some(item.value) == value);
    let chosen = picked.unwrap_or(0);
    let state = window
        .use_keyed_state(ElementId::Name(format!("{id}-state").into()), cx, |_, _| GroupState::default());
    let focus = state.update(cx, |state, cx| {
        if state.focus.len() != count {
            state.focus = (0..count).map(|_| cx.focus_handle()).collect();
        }
        state.focus.clone()
    });
    // The highlight's box relative to the frame while it slides; it starts once the items were measured.
    let (target, width, hovered) = {
        let state = state.read(cx);
        let target = state
            .items
            .get(chosen)
            .filter(|_| state.items.len() == count && picked.is_some())
            .map(|bounds| Bounds { origin: bounds.origin - state.frame.origin, size: bounds.size });
        (target, state.frame.size.width, state.hovered)
    };
    let slide = target
        .map(|target| {
            let policy = Transition::new(DURATION_200).easing(EASE_OUT);
            transition_with_status((ElementId::Name(id.clone()), "indicator"), target, policy, window, cx)
        })
        .filter(|motion| matches!(motion.status, MotionStatus::Delayed | MotionStatus::Running))
        .map(|motion| motion.value);
    // Whatever touches the group's rounded corners rounds itself.
    let inner = radius::LG - px(1.0);
    let measure_frame = {
        let state = state.clone();
        canvas(
            move |bounds, window, cx| {
                state.update(cx, |state, _| {
                    // The first measurement: draw again, so the highlight's transition starts from there.
                    if state.items.is_empty() {
                        window.request_animation_frame();
                    }
                    state.frame = bounds;
                })
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    };
    let toggles = items.into_iter().enumerate().map(|(i, item)| {
        let on = Some(i) == picked;
        let stop = i == chosen;
        let disabled = look.disabled;
        let on_change = on_change.clone();
        let measure = {
            let state = state.clone();
            canvas(
                move |bounds, _, cx| {
                    state.update(cx, |state, _| {
                        if state.items.len() != count {
                            state.items = vec![Bounds::default(); count];
                        }
                        state.items[i] = bounds;
                    })
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let track_hover = {
            let state = state.clone();
            move |now: &bool, _: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    if *now {
                        state.hovered = Some(i);
                    } else if state.hovered == Some(i) {
                        state.hovered = None;
                    }
                    cx.notify();
                });
            }
        };
        let ring = focus_visible(&focus[i], window, cx);
        let toggle = BaseToggle::new(("toggle", i))
            .pressed(on)
            .disabled(disabled)
            .accessibility_label(item.label.clone())
            .track_focus(&focus[i])
            .tab_stop(stop && !disabled)
            .on_change(move |_, _, window, cx| {
                if !on && !disabled {
                    on_change(item.value, window, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_hover(track_hover)
            .relative()
            .when(!look.small, |this| this.min_h(space(8.0)).min_w(space(8.0)).px(space(3.5)))
            .when(look.small, |this| this.min_h(space(7.0)).min_w(space(7.0)).px(space(2.5)))
            .whitespace_nowrap()
            .when(!disabled, |this| this.cursor_pointer())
            .when(disabled, |this| this.cursor_not_allowed())
            .when(i == 0, |this| this.rounded_l(inner))
            .when(i + 1 == count, |this| this.rounded_r(inner))
            // While the highlight slides, it is drawn beneath the items.
            .when(on && slide.is_none(), |this| this.bg(rgb(color::MODE)))
            // `foreground` while hovered, which the chosen item has anyway.
            .text_color(rgb(if on || (hovered == Some(i) && !disabled) {
                color::FOREGROUND
            } else {
                color::MUTED_FOREGROUND
            }))
            .child(measure)
            .when(!on && hovered == Some(i), |this| {
                this.child(div().id(("toggle-hovered", i)).absolute().size_0().test_support())
            })
            .child(
                label(look.small)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(transparent_black())
                    .child(item.label.clone()),
            )
            .child(
                label(look.small)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(on, |this| this.font_weight(FontWeight::SEMIBOLD))
                    .child(item.label),
            )
            // The focus ring inside, as the group clips its items.
            .when(ring, |this| {
                this.child(
                    focus_outline(px(0.0), -2.0)
                        .when(i == 0, |this| this.rounded_l(inner))
                        .when(i + 1 == count, |this| this.rounded_r(inner)),
                )
            });
        reveal_focus(&focus[i], toggle)
    });
    let frame = clickable(
        div()
            .id(ElementId::Name(format!("{id}-frame").into()))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            // Not clipping: the disabled look covers the border too.
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::INPUT))
            .key_context(ROW)
            .child(measure_frame)
            .when_some(slide, |this, bounds| {
                let corner = f32::from(inner);
                let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
                this.child(
                    div()
                        .id("toggle-indicator")
                        .absolute()
                        .left(bounds.left())
                        .top(bounds.top())
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .rounded_l(px((corner - left).max(0.0)))
                        .rounded_r(px((corner - (f32::from(width) - right)).max(0.0)))
                        .bg(rgb(color::MODE))
                        .test_support(),
                )
            })
            .child(
                BaseToggleGroup::new(ElementId::Name(format!("{id}-items").into())).flex().children(toggles),
            )
            .when(look.disabled, |this| this.child(scrim(Corners::all(radius::LG), Edges::all(px(1.0))))),
    );
    // Disabled in a layer, for the scrim to cover the border.
    div().id(ElementId::Name(id)).flex().flex_none().child(if look.disabled {
        super::layered(frame).into_any_element()
    } else {
        frame.into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, TestAppContext};

    use super::*;

    struct Group {
        value: bool,
        disabled: bool,
    }

    impl Render for Group {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let items =
                vec![Toggle { value: false, label: "A".into() }, Toggle { value: true, label: "B".into() }];
            let group = cx.entity().downgrade();
            let choose = move |value, _: &mut Window, cx: &mut App| {
                let _ = group.update(cx, |group, cx| {
                    group.value = value;
                    cx.notify();
                });
            };
            let look = ToggleLook { small: false, disabled: self.disabled };
            toggle_group_with("group", items, Some(self.value), look, choose, window, cx).test_support()
        }
    }

    /// A disabled group's items are announced as disabled, and a click chooses nothing.
    #[gpui_kit::test]
    fn a_disabled_group_chooses_nothing(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Group { value: false, disabled: true });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.within("group").find(("toggle", 1usize)).disabled(), Some(true));
            window.within("group").click(("toggle", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!window.update(cx, |group, _, _| group.value).unwrap());
    }

    /// Only the item under the pointer looks hovered, also after choosing items one after the other with the
    /// pointer: the item that was chosen before keeps no hover from back then.
    #[gpui_kit::test]
    fn hover_follows_the_pointer_across_choices(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Group { value: false, disabled: false });
        let hovered = |cx: &mut TestAppContext, i: usize| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find(("toggle-hovered", i)).is_some()
            })
            .unwrap()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.within("group").hover(("toggle", 1usize), cx);
        })
        .unwrap();
        assert!(hovered(cx, 1), "the item under the pointer");
        cx.update_window(window.into(), |_, window, cx| window.within("group").click(("toggle", 1usize), cx))
            .unwrap();
        cx.run_until_parked();
        assert!(window.update(cx, |group, _, _| group.value).unwrap());
        assert!(!hovered(cx, 1), "chosen: no hover look");
        cx.update_window(window.into(), |_, window, cx| {
            window.within("group").hover(("toggle", 0usize), cx);
            window.within("group").click(("toggle", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!window.update(cx, |group, _, _| group.value).unwrap());
        assert!(!hovered(cx, 1), "the item chosen before is not under the pointer");
        assert!(!hovered(cx, 0));
    }

    /// Tab reaches the chosen item only; the arrows move the focus round the items without choosing, Home and End to
    /// the first and last, and Enter chooses.
    #[gpui_kit::test]
    fn the_arrows_move_the_focus_between_the_items(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Group { value: true, disabled: false });
        let press = |key: &str, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
                window.render_frame(cx);
                [0usize, 1].map(|i| window.within("group").find(("toggle", i)).focused() == Some(true))
            })
            .unwrap()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.focus_next(cx);
        })
        .unwrap();
        assert_eq!(press("right", cx), [true, false], "from the chosen item round to the first");
        assert_eq!(press("right", cx), [false, true], "one item on, not two");
        assert_eq!(press("left", cx), [true, false]);
        assert_eq!(press("end", cx), [false, true]);
        assert_eq!(press("home", cx), [true, false]);
        assert!(window.update(cx, |group, _, _| group.value).unwrap(), "nothing chosen yet");
        press("enter", cx);
        assert!(!window.update(cx, |group, _, _| group.value).unwrap());
    }

    /// The highlight slides only after a change, from the old item towards the new one; not on the first frame.
    #[gpui_kit::test]
    fn the_highlight_slides_on_a_change(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Group { value: false, disabled: false });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("toggle-indicator").is_none(), "no animation at first");
        })
        .unwrap();
        window
            .update(cx, |group, _, cx| {
                group.value = true;
                cx.notify();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let indicator = window.find("toggle-indicator").bounds();
            let first = window.within("group").find(("toggle", 0usize)).bounds();
            let second = window.within("group").find(("toggle", 1usize)).bounds();
            assert!(indicator.left() >= first.left() && indicator.left() < second.left(), "{indicator:?}");
            assert_eq!(indicator.size.height, first.size.height);
        })
        .unwrap();
        cx.executor().advance_clock(DURATION_200);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("toggle-indicator").is_none(), "the highlight is back on its item");
        })
        .unwrap();
    }

    struct Spot {
        focus: FocusHandle,
        ring: bool,
    }

    impl Render for Spot {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // As the main view does.
            track_input(window, cx);
            self.ring = field_focus_visible("field".into(), &self.focus, window, cx);
            div()
                .id("spot")
                .test_support()
                .track_focus(&self.focus)
                .size(px(40.0))
                .capture_any_mouse_down(|_, window, cx| pointer_pressed(window, cx))
                .on_click(|_, _, _| {})
        }
    }

    /// A text field shows its ring where Tab brought the focus, not after a click or a shortcut, also while typing.
    #[gpui_kit::test]
    fn a_field_rings_only_when_tab_brought_the_focus(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Spot { focus: cx.focus_handle(), ring: false });
        // As the windows do.
        let _keys = cx.update(|cx| cx.intercept_keystrokes(|e, _, cx| key_pressed(&e.keystroke, cx)));
        let focus = window.update(cx, |spot, _, _| spot.focus.clone()).unwrap();
        let ring = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            window.update(cx, |spot, _, _| spot.ring).unwrap()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("spot", cx);
            focus.focus(window, cx);
        })
        .unwrap();
        assert!(!ring(cx), "clicked");
        cx.update_window(window.into(), |_, window, cx| window.press("a", cx)).unwrap();
        assert!(!ring(cx), "typed into after a click");
        cx.update_window(window.into(), |_, window, cx| window.blur(cx)).unwrap();
        assert!(!ring(cx), "left");
        for (key, rings) in [("ctrl-f", false), ("tab", true)] {
            cx.update_window(window.into(), |_, window, cx| {
                window.blur(cx);
                window.press(key, cx);
                focus.focus(window, cx);
            })
            .unwrap();
            assert_eq!(ring(cx), rings, "{key}");
        }
        cx.update_window(window.into(), |_, window, cx| window.press("a", cx)).unwrap();
        assert!(ring(cx), "typed into after Tab");
        cx.update_window(window.into(), |_, window, cx| window.hover("spot", cx)).unwrap();
        assert!(ring(cx), "the pointer moved over it");
    }

    /// Moving the pointer keeps a button's ring (`:focus-visible`); pressing it takes the ring away.
    #[gpui_kit::test]
    fn the_rings_stay_until_a_pointer_press(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Spot { focus: cx.focus_handle(), ring: false });
        let keyboard = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            cx.update(|cx| keyboard_input(cx))
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        assert!(keyboard(cx), "a key pressed");
        cx.update_window(window.into(), |_, window, cx| window.hover("spot", cx)).unwrap();
        assert!(keyboard(cx), "the pointer moved");
        assert!(!cx.update_window(window.into(), |_, window, _| window.last_input_was_keyboard()).unwrap());
        cx.update_window(window.into(), |_, window, cx| window.click("spot", cx)).unwrap();
        assert!(!keyboard(cx), "the pointer pressed");
    }
}
