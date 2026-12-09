//! Every problem of the cue in one box (`Notices.svelte`): a `<details>` open at first, its summary ("2 notices"
//! with the warning icon and a caret) opening and closing it; a notice with a place names its tab ("→ Sound") and
//! reveals its field on a click.
//!
//! The summary and the notices are gpui-base buttons (role, focus, Enter) with the web UI's look: the summary
//! announces whether it is expanded, as `<summary>` does.

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, MouseButton, div, px, rgb};

use super::body::InspectorBody;
use super::tabs::{Notice, TabDef};
use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::icon;

/// The box (`group mx-4 mb-2.5 rounded-lg border border-stop-line bg-panel-2 text-xs`), nothing without notices.
pub fn notices(
    body: &InspectorBody,
    notices: &[Notice],
    tabs: &[TabDef],
    cx: &mut Context<InspectorBody>,
) -> Option<AnyElement> {
    if notices.is_empty() {
        return None;
    }
    let open = body.notices_open;
    // `flex cursor-pointer items-center gap-2 px-3 py-1 text-stop-soft`.
    let summary = BaseButton::new("notices-summary")
        .accessibility_label(t!("inspector.notices", count = notices.len()))
        .on_click(cx.listener(|body, _, _, cx| body.toggle_notices(cx)))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .aria_expanded(open)
        .flex()
        .items_center()
        .gap(space(2.0))
        .px(space(3.0))
        .py(space(1.0))
        .cursor_pointer()
        .text_color(rgb(color::STOP_SOFT))
        .child(icon(Icon::Warning, px(14.0)))
        .child(
            div()
                .flex_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t!("inspector.notices", count = notices.len())),
        )
        // The caret turns over while open (`group-open:rotate-180`).
        .child(
            div()
                .flex()
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(icon(if open { Icon::CaretUp } else { Icon::CaretDown }, px(14.4))),
        );
    let items = open.then(|| {
        let rows = notices.iter().enumerate().map(|(i, notice)| {
            let label =
                notice.tab.and_then(|tab| tabs.iter().find(|other| other.id == tab)).map(|tab| &tab.label);
            match label {
                Some(label) => {
                    let group = gpui_kit::SharedString::from(format!("notice-{i}"));
                    let shown = notice.clone();
                    BaseButton::new(("notice", i))
                        .accessibility_label(format!("{} → {label}", notice.text))
                        .on_click(cx.listener(move |body, _, _, cx| body.reveal(&shown, cx)))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .group(group.clone())
                        .flex()
                        .w_full()
                        .gap(space(2.0))
                        .cursor_pointer()
                        .rounded(radius::XS)
                        .text_color(rgb(color::STOP_SOFT))
                        .child(
                            div()
                                .id(("notice-text", i))
                                .flex_1()
                                .group_hover(group.clone(), |style| style.underline())
                                .child(notice.text.clone()),
                        )
                        .child(
                            div()
                                .id(("notice-tab", i))
                                .flex_none()
                                .text_color(rgb(color::MUTED_FOREGROUND))
                                .group_hover(group, |style| style.underline())
                                .child(format!("→ {label}")),
                        )
                        .into_any_element()
                }
                None => div().text_color(rgb(color::STOP_SOFT)).child(notice.text.clone()).into_any_element(),
            }
        });
        // `flex flex-col gap-1 px-3 pt-0 pb-2 pl-8.5`.
        div().flex().flex_col().gap(space(1.0)).pr(space(3.0)).pb(space(2.0)).pl(space(8.5)).children(rows)
    });
    Some(
        div()
            .id("notices")
            .flex_none()
            .mx(space(4.0))
            .mb(space(2.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::STOP_LINE))
            .bg(rgb(color::PANEL_2))
            .text(text::XS)
            .child(summary)
            .children(items)
            .into_any_element(),
    )
}
