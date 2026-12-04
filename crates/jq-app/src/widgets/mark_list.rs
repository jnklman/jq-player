//! The marks of a sound cue (`MarkList.svelte`): each one an editable time (`w-24 font-mono text-xs`, step 0.01 s)
//! with its remove button, and "+ Mark", which adds one at `next` (none: the button is disabled). A changed list is
//! sorted, each time once ([`crate::sound_times::tidy`]); a time that is not one puts the mark back.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, SharedString, Window, div, px};

use super::{NumberField, NumberSpec, Tip, TipExt, ghost, icon, outline, outline_content};
use crate::assets::Icon;
use crate::i18n::t;
use crate::input::round_ms;
use crate::sound_times::tidy;
use crate::theme::{radius, space};

/// What a [`mark_list`] calls with the new marks.
type OnMarks = dyn Fn(Vec<f64>, &mut Window, &mut App);

/// The list; `key` tells its fields apart from another list's.
#[allow(clippy::too_many_arguments)]
pub fn mark_list(
    key: &str,
    marks: &[f64],
    next: Option<f64>,
    next_tip: impl Into<SharedString>,
    disabled: bool,
    on_change: impl Fn(Vec<f64>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let on_change: Rc<OnMarks> = Rc::new(on_change);
    let items: Vec<_> = marks
        .iter()
        .enumerate()
        .map(|(i, &mark)| {
            let name: SharedString = t!("marks.mark_secs", number = i + 1).into();
            let field = window.use_keyed_state(
                ElementId::Name(format!("{key}-mark-{i}").into()),
                cx,
                |window, cx| NumberField::new(name.clone(), NumberSpec::default(), window, cx),
            );
            let list = marks.to_vec();
            let changed = on_change.clone();
            field.update(cx, |field, cx| {
                field.on_change(move |value, window, cx| {
                    if let Some(value) = value {
                        let moved =
                            list.iter().enumerate().map(|(at, &old)| if at == i { value } else { old });
                        changed(tidy(moved), window, cx);
                    }
                });
                let spec =
                    NumberSpec { min: Some(0.0), max: None, step: 0.01, integer: false, optional: false };
                field.configure(spec, None, SharedString::default(), window, cx);
                field.set_mono(true, cx);
                field.show(Some(round_ms(mark)), disabled, window, cx);
            });
            let list = marks.to_vec();
            let changed = on_change.clone();
            let remove = ghost(ElementId::Name(format!("{key}-mark-remove-{i}").into()), !disabled, cx)
                .size(space(7.0))
                .flex_none()
                .rounded(radius::MD)
                .accessibility_label(t!("marks.remove", number = i + 1))
                .on_click(move |_, window, cx| {
                    let rest =
                        list.iter().enumerate().filter(|(at, _)| *at != i).map(|(_, mark)| *mark).collect();
                    changed(rest, window, cx);
                })
                .child(div().flex().child(icon(Icon::X, px(19.2))));
            div().flex().items_center().gap(space(0.5)).child(div().w(space(24.0)).child(field)).child(remove)
        })
        .collect();
    let list = marks.to_vec();
    let add = outline(ElementId::Name(format!("{key}-mark-add").into()), !disabled && next.is_some(), cx)
        .accessibility_label(t!("marks.add"))
        .on_click(move |_, window, cx| {
            if let Some(next) = next {
                on_change(tidy(list.iter().copied().chain([next])), window, cx);
            }
        })
        .child(outline_content().child(t!("marks.add")))
        .with_tip(Tip::new(next_tip));
    div().flex().flex_wrap().items_center().gap(space(1.5)).children(items).child(add)
}
