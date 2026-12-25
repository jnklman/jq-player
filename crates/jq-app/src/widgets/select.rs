//! The select and the button of a folder to choose, both a button in the app's field box.
//!
//! The select is the shared dropdown menu ([`super::Menu`]) with radio items (13 px, the check at the right) under a
//! trigger of its own; the menu is at least as wide as the trigger.

use std::rc::Rc;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Div, ElementId, IntoElement, SharedString, Window, div, px, rgb};

use super::{Button, Colors, MenuExt, MenuItem, MenuTrigger, icon};
use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{StyleExt, color, radius, space, text};

/// An entry of a [`select`].
#[derive(Clone)]
pub struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    pub disabled: bool,
    /// The heading of the group it is in: where it differs from the entry's before, a separator and the heading come
    /// first.
    pub heading: Option<SharedString>,
}

impl<T> Choice<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self { value, label: label.into(), disabled: false, heading: None }
    }

    /// In the group under `heading`.
    pub fn under(mut self, heading: impl Into<SharedString>) -> Self {
        self.heading = Some(heading.into());
        self
    }
}

/// The choices with a value they lack (a host no longer offered) kept as a choice of its own, under `label`.
pub fn with_missing<T: PartialEq + Clone>(
    mut choices: Vec<Choice<T>>,
    value: Option<&T>,
    label: impl Into<SharedString>,
) -> Vec<Choice<T>> {
    if let Some(value) = value
        && !choices.iter().any(|choice| choice.value == *value)
    {
        choices.push(Choice::new(value.clone(), label));
    }
    choices
}

/// A select: the chosen entry's label in a trigger of the field box with a 14 px caret at its right, disabled in
/// `fg_2`; a click opens the choices, the chosen one checked; picking one calls `on_change`. `name` is its accessible
/// name. The choices (at least 144 px, and as wide as the trigger) open below the trigger, centred on it and growing
/// from the middle of their top edge; choices with a [heading](Choice::heading) are grouped under it.
pub fn select<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: &T,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    select_or(id, choices, Some(value), SharedString::default(), disabled, name, on_change)
}

/// A [`select`] whose value may be none of the choices: the trigger shows `placeholder` then, in `muted_foreground`
/// (several cues that differ: "mixed").
pub fn select_or<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: Option<&T>,
    placeholder: SharedString,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    let name: SharedString = name.into();
    let chosen =
        choices.iter().find(|choice| Some(&choice.value) == value).map(|choice| choice.label.clone());
    let placeholder = chosen.is_none().then_some(placeholder);
    let shown = div()
        .min_w_0()
        .truncate()
        .when(placeholder.is_some(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
        .child(chosen.or(placeholder).unwrap_or_default());
    let trigger = field_button(id, name.clone(), disabled, shown, icon(Icon::CaretDown, px(14.0)));
    let value = value.cloned();
    let on_change = Rc::new(on_change);
    trigger
        .menu(Anchor::TopCenter, move |menu, _, _| {
            let mut group: Option<&SharedString> = None;
            choices.iter().enumerate().fold(
                menu.accessibility_label(name.clone()).min_width(space(36.0)),
                |menu, (i, choice)| {
                    let menu = match &choice.heading {
                        Some(heading) if group != Some(heading) => {
                            group = Some(heading);
                            let menu = if i == 0 { menu } else { menu.separator() };
                            menu.heading(heading.clone())
                        }
                        _ => menu,
                    };
                    let on_change = on_change.clone();
                    let picked = choice.value.clone();
                    // The chosen one again changes nothing: a handler that builds the value anew (a control cue's
                    // targets, a jump's mark) would otherwise reset what goes with it.
                    let current = Some(&choice.value) == value.as_ref();
                    menu.item(
                        MenuItem::new(choice.label.clone())
                            .checked(current)
                            .disabled(choice.disabled)
                            .on_click(move |window, cx| {
                                if !current {
                                    on_change(picked.clone(), window, cx);
                                }
                            }),
                    )
                },
            )
        })
        .stretch()
        .fit_trigger()
}

/// A button in the app's field box: `shown` at its left, `glyph` in `muted_foreground` at its right; disabled in
/// `fg_2`.
fn field_button(
    id: impl Into<ElementId>,
    name: SharedString,
    disabled: bool,
    shown: Div,
    glyph: impl IntoElement,
) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                // Also the border, which the hover keeps.
                .color(rgb(color::INPUT).into())
                .foreground(rgb(if disabled { color::FG_2 } else { color::FOREGROUND }).into())
                .hover(rgb(color::BACKGROUND).into())
                .active(rgb(color::BACKGROUND).into()),
        )
        .accessibility_label(name)
        .disabled(disabled)
        .field()
        .h_auto()
        .min_h(space(8.0))
        .w_full()
        .min_w_0()
        .p_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::INPUT))
        // A custom variant rests at 20 % of its colour and hovers in `hover` with its colour as the border: the fill
        // is set here, so the button looks the same hovered or not.
        .bg(rgb(color::BACKGROUND))
        .font_weight(gpui_kit::FontWeight::NORMAL)
        .cursor_pointer()
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space(1.5))
                .pl(space(2.5))
                .pr(space(2.0))
                .text(text::SM)
                .child(shown)
                .child(div().flex().flex_none().text_color(rgb(color::MUTED_FOREGROUND)).child(glyph)),
        )
}

/// A folder to choose: its path in the field box, cut off at its start where it has no room, a folder at its right;
/// without one "Choose folder …" in `muted_foreground`. The caller makes a click open the picker. `name` is what the
/// folder is for; its accessible name says the path too.
pub fn folder_input(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    dir: Option<&std::path::Path>,
) -> Button {
    let path = dir.map(|dir| dir.display().to_string());
    let name: SharedString = match &path {
        Some(path) => format!("{}: {path}", name.into()).into(),
        None => name.into(),
    };
    let shown = div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .when(path.is_none(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
        .child(path.unwrap_or_else(|| t!("input.choose_folder")));
    field_button(id, name, false, shown, icon(Icon::FolderOpen, px(16.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_value_stays_a_choice() {
        let choices = vec![Choice::new(String::new(), "Default"), Choice::new("ALSA".to_owned(), "ALSA")];
        assert_eq!(with_missing(choices.clone(), Some(&"ALSA".to_owned()), "gone").len(), 2);
        let kept = with_missing(choices, Some(&"JACK".to_owned()), "JACK (gone)");
        assert_eq!(kept.last().map(|choice| choice.label.as_ref()), Some("JACK (gone)"));
    }

    struct Picker;

    impl Render for Picker {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "Two")];
            div().size_full().p(px(40.0)).child(
                div()
                    .w(px(320.0))
                    .child(select("picker", choices, &1, false, "Picker", |_, _, _| {}).stretch()),
            )
        }
    }

    /// A select's choices open below it centred on it, so they grow from the middle of their top edge, and at least as
    /// wide as it: the trigger's width inside their padding and border.
    #[gpui_kit::test]
    fn a_selects_choices_open_centred_below_it(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.add_window(|_, _| Picker);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("picker", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let (trigger, menu) = (window.find("picker").bounds(), window.find("menu").bounds());
            assert_eq!(
                menu.size.width,
                trigger.size.width + px(10.0),
                "as wide as the trigger inside: {menu:?}"
            );
            assert!(
                (menu.center().x - trigger.center().x).abs() < px(1.0),
                "centred: {menu:?} under {trigger:?}"
            );
            assert!(menu.top() > trigger.bottom(), "below it");
        })
        .unwrap();
    }

    struct LongPicker(gpui_kit::Pixels);

    impl Render for LongPicker {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "A very long title ".repeat(40))];
            div().size_full().p(px(40.0)).child(div().w(self.0).child(select(
                "picker",
                choices,
                &1,
                false,
                "Picker",
                |_, _, _| {},
            )))
        }
    }

    /// A very long choice is cut off: the list gets no wider than 400 px, or than its field where that is wider, and
    /// its items stay one line high.
    #[gpui_kit::test]
    fn a_long_choice_does_not_widen_the_list(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        for (field, width) in [(200.0, 400.0), (600.0, 610.0)] {
            let window = cx.add_window(move |_, _| LongPicker(px(field)));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("picker", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let (menu, item) =
                    (window.find("menu").bounds(), window.find(("menu-item", 1usize)).bounds());
                assert_eq!(menu.size.width, px(width), "under a field of {field}");
                assert_eq!(item.size.width, px(width - 10.0));
                assert_eq!(item.size.height, px(30.0));
            })
            .unwrap();
        }
    }

    struct Recorder(Rc<std::cell::RefCell<Vec<i32>>>);

    impl Render for Recorder {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.0.clone();
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "Two")];
            div().size_full().p(px(40.0)).child(div().w(px(320.0)).child(select(
                "picker",
                choices,
                &1,
                false,
                "Picker",
                move |value, _, _| picked.borrow_mut().push(value),
            )))
        }
    }

    /// Picking the chosen one again changes nothing; another one is passed on.
    #[gpui_kit::test]
    fn picking_the_chosen_one_again_changes_nothing(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let picked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let window = cx.add_window({
            let picked = picked.clone();
            move |window, cx| {
                let view = cx.new(|_| Recorder(picked));
                gpui_kit::base::Root::new(view, window, cx)
            }
        });
        for item in [0usize, 1] {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("picker", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                window.click(("menu-item", item), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(*picked.borrow(), vec![2]);
    }
}
