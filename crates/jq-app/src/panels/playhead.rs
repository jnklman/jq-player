//! The playhead cue: the cue at the playhead, read-only and in full. Unlike the transport and the cue list nothing here
//! is cut off, so long titles, script references and detail texts can be read during the show: they wrap, and the panel
//! scrolls (back to the top for another cue). The detail text shows its formatting ([`rich_text`]). The texts can be
//! selected and copied, with gpui-base's window-wide text selection.
//!
//! [`rich_text`]: crate::rich_text

use crate::widgets::scroll_scope;
use std::time::Instant;

use gpui_kit::base::SelectableText;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Div, Entity, FontWeight, MouseButton, Point, ScrollHandle, SharedString, Stateful,
    TestSupportExt, Window, div, font, px, rgb,
};
use jq_show::CueId;

use super::PanelId;
use super::frame::PanelFrame;
use crate::i18n::t;
use crate::model::ShowModel;
use crate::rich_text;
use crate::store::Store;
use crate::theme::{StyleExt, color, font as fonts, space, text};
use crate::widgets::{HoverBar, baseline, smooth_wheel, tracked};

/// What the panel shows.
#[derive(Debug, PartialEq)]
pub enum Shown {
    Cue {
        number: String,
        /// The title; `None` without one (the panel says "(untitled)", dimmed).
        title: Option<String>,
        script_ref: String,
        notes: String,
    },
    /// The playhead is past the last cue.
    EndOfList,
    NoCues,
}

impl Shown {
    pub fn of(show: Option<&ShowModel>, playhead: Option<CueId>) -> Self {
        let Some(show) = show else {
            return Shown::NoCues;
        };
        match playhead.and_then(|id| show.cue(id)) {
            Some(cue) => Shown::Cue {
                number: cue.number.clone(),
                title: (!cue.title.is_empty()).then(|| cue.title.clone()),
                script_ref: cue.script_ref.clone(),
                notes: cue.notes.clone(),
            },
            None if show.cues().is_empty() => Shown::NoCues,
            None => Shown::EndOfList,
        }
    }
}

pub struct PlayheadCue {
    store: Entity<Store>,
    /// The cue shown, which the scroll position is for.
    cue: Option<CueId>,
    scroll: ScrollHandle,
    /// When the scrollbar shows.
    bar: HoverBar,
}

impl PlayheadCue {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            let playhead = store.read(cx).state.playhead;
            if playhead != this.cue {
                this.cue = playhead;
                this.scroll.set_offset(Point::default());
            }
            cx.notify();
        })
        .detach();
        let cue = store.read(cx).state.playhead;
        Self { store, cue, scroll: ScrollHandle::new(), bar: HoverBar::default() }
    }
}

/// A caption over a text: 11 px, semibold, upper case and spaced, in `muted_foreground`.
fn caption(text: &str, window: &Window) -> Div {
    let size = text::scaled(11.0);
    let semibold = gpui_kit::Font { weight: FontWeight::SEMIBOLD, ..font(fonts::SANS) };
    div().flex().text_color(rgb(color::MUTED_FOREGROUND)).child(tracked(
        &text.to_uppercase(),
        semibold,
        size.size,
        size.line,
        px(0.8),
        window,
    ))
}

/// A captioned block.
fn block(id: &'static str, title: &str, body: impl IntoElement, window: &Window) -> Stateful<Div> {
    div().id(id).flex().flex_col().gap(space(1.0)).child(caption(title, window)).child(body)
}

fn cue(number: String, title: Option<String>, script_ref: String, notes: String, window: &Window) -> Div {
    // Number and title share their baseline: the one whose baseline lies higher in its line moves down.
    let (number_size, title_size) = (text::XL2, text::XL);
    let shown_title = title.clone().unwrap_or_else(|| t!("group.untitled"));
    let first_line = shown_title.lines().next().unwrap_or_default();
    let number_base = baseline(window, &number, fonts::MONO, number_size.size, number_size.line);
    let title_base = baseline(window, first_line, fonts::SANS, title_size.size, title_size.line);
    let shift = number_base - title_base;
    let body = text::scaled(15.0);
    let head = div()
        .flex()
        .items_start()
        .gap(space(3.0))
        .child(
            div()
                .id("playhead-number")
                .test_support()
                .flex_none()
                .when(shift < px(0.0), |this| this.mt(-shift))
                .mono()
                .text(number_size)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY))
                .cursor_text()
                .child(SelectableText::new("number", number)),
        )
        .child(
            div()
                .id("playhead-title")
                .test_support()
                .min_w_0()
                .flex_1()
                .when(shift > px(0.0), |this| this.mt(shift))
                .text(title_size)
                .font_weight(FontWeight::SEMIBOLD)
                .when(title.is_none(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                .cursor_text()
                .child(SelectableText::new("title", shown_title)),
        );
    let script_ref = (!script_ref.is_empty()).then(|| {
        let text = div()
            .text(body)
            .text_color(rgb(color::FG_2))
            .cursor_text()
            .child(SelectableText::new("script-ref", script_ref));
        block("playhead-script-ref", &t!("playhead.script_ref"), text, window).test_support()
    });
    let notes = (!notes.is_empty()).then(|| {
        let (plain, styles) = rich_text::highlights(&notes);
        let text =
            div().text(body).cursor_text().child(SelectableText::new("notes", plain).highlights(styles));
        block("playhead-notes", &t!("inspector.tab.notes"), text, window).test_support()
    });
    div()
        .flex()
        .flex_col()
        .gap(space(4.0))
        .px(space(4.0))
        .py(space(3.0))
        .child(head)
        .children(script_ref)
        .children(notes)
}

impl Render for PlayheadCue {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let content = match Shown::of(store.show.as_ref(), store.state.playhead) {
            Shown::Cue { number, title, script_ref, notes } => {
                cue(number, title, script_ref, notes, window).into_any_element()
            }
            empty => {
                let text: SharedString = if empty == Shown::EndOfList {
                    t!("playhead.end_of_list")
                } else {
                    t!("playhead.no_cues")
                }
                .into();
                div()
                    .id("playhead-empty")
                    .test_support()
                    .p(space(4.0))
                    .text(text::arbitrary(13.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(text)
                    .into_any_element()
            }
        };
        let scroller = scroll_scope(
            &self.scroll,
            div()
                .id("playhead-scroll")
                .size_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.scroll)
                .child(content),
        );
        let area = div()
            .id("playhead-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(smooth_wheel("playhead-wheel", &self.scroll))
            .child(scroller)
            .children(self.bar.scrollbar(&self.scroll, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)));
        PanelFrame::new(PanelId::Playhead.title()).panel(PanelId::Playhead).child(area)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};
    use jq_backend::channel::Backend;
    use jq_show::{Cue, CueKind, Show};

    use super::*;
    use crate::model::View;

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Scene(Default::default()));
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    fn show(cues: Vec<Cue>) -> ShowModel {
        ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() })
    }

    #[test]
    fn what_the_panel_shows() {
        let mut first = cue("1", "");
        first.script_ref = "p. 3".into();
        first.notes = "**Go** on the bell".into();
        let model = show(vec![first]);
        let id = model.cues()[0].id;
        assert_eq!(
            Shown::of(Some(&model), Some(id)),
            Shown::Cue {
                number: "1".into(),
                title: None,
                script_ref: "p. 3".into(),
                notes: "**Go** on the bell".into()
            }
        );
        assert_eq!(Shown::of(Some(&model), None), Shown::EndOfList);
        assert_eq!(Shown::of(Some(&show(Vec::new())), None), Shown::NoCues);
        assert_eq!(Shown::of(None, None), Shown::NoCues);
    }

    /// The captions show only with something under them; past the end the panel says so.
    #[gpui_kit::test]
    fn blocks_show_what_the_cue_has(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let mut first = cue("1", "One");
        first.notes = "Note".into();
        let model = show(vec![first]);
        let id = model.cues()[0].id;
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(model)));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| PlayheadCue::new(store, cx)
        });
        let present = |cx: &mut TestAppContext, ids: [&'static str; 4]| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                ids.map(|id| window.try_find(id).is_some())
            })
            .unwrap()
        };
        let ids = ["playhead-number", "playhead-script-ref", "playhead-notes", "playhead-empty"];
        assert_eq!(present(cx, ids), [false, false, false, true]);
        store.update(cx, |store, cx| {
            store.state.playhead = Some(id);
            cx.notify();
        });
        assert_eq!(present(cx, ids), [true, false, true, false]);
    }

    /// The next cue is read from its top; what else the show does leaves the scroll position alone.
    #[gpui_kit::test]
    fn another_cue_scrolls_to_the_top(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let long = |number: &str| {
            let mut long = cue(number, "Long");
            long.notes = "line\n".repeat(200);
            long
        };
        let model = show(vec![long("1"), long("2")]);
        let ids = [model.cues()[0].id, model.cues()[1].id];
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(model)));
        store.update(cx, |store, _| store.state.playhead = Some(ids[0]));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| PlayheadCue::new(store, cx)
        });
        let scrolled = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            window.update(cx, |panel, _, _| f32::from(panel.scroll.offset().y)).unwrap()
        };
        assert_eq!(scrolled(cx), 0.0);
        window
            .update(cx, |panel, _, _| panel.scroll.set_offset(gpui_kit::point(px(0.0), px(-300.0))))
            .unwrap();
        store.update(cx, |_, cx| cx.notify());
        assert_eq!(scrolled(cx), -300.0);
        store.update(cx, |store, cx| {
            store.state.playhead = Some(ids[1]);
            cx.notify();
        });
        assert_eq!(scrolled(cx), 0.0);
    }
}
