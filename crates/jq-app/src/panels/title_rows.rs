//! The title rows and the inspector's tabs with the real text widths, which the headless test platform does not have.

use std::sync::mpsc::channel;

use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyView, Context, HeadlessAppContext, Window, div, px, size};
use jq_backend::channel::Backend;
use jq_i18n::Lang;
use jq_show::{Cue, CueId, CueKind, Show, SoundCue};

use super::cues::toolbar::FULL_ROW;
use super::{PanelId, board, view};
use crate::layout::Mode;
use crate::model::{ShowModel, View};
use crate::panel_windows::{self, view::PanelWindow};
use crate::store::Store;
use crate::theme::{StyleExt, font, text};

struct Holder(AnyView);

impl Render for Holder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().font_family(font::SANS).text(text::SM).child(self.0.clone())
    }
}

/// Where the buttons `ids` of panel `id` are at a width: from the left of the first to the right of the last, and
/// whether they are in one row; in the main window or in the panel's `own_window`.
fn row(id: PanelId, mode: Mode, width: f32, own_window: bool, ids: &[&'static str]) -> (f32, f32, bool) {
    let mut show = View { show: crate::board::tests::board(), ..View::default() };
    show.settings.show_mode = mode == Mode::Show;
    row_of(show, None, id, width, own_window, ids)
}

/// [`row`] on a show with a cue of it selected.
fn row_of(
    show: View,
    selected: Option<CueId>,
    id: PanelId,
    width: f32,
    own_window: bool,
    ids: &[&'static str],
) -> (f32, f32, bool) {
    let mut cx = HeadlessAppContext::new(gpui_kit::platform::current_platform(true).text_system());
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::load_fonts(cx);
        crate::theme::style_components(cx);
    });
    let (requests, _sent) = channel();
    let store = cx.update(|cx| cx.new(|_| Store::new(Backend::new(requests), Some(ShowModel::new(show)))));
    cx.update(|cx| store.update(cx, |store, cx| store.select(selected, cx)));
    let window = cx
        .open_window(size(px(width), px(400.0)), |window, cx| {
            let view = if own_window {
                cx.new(|cx| PanelWindow::new(store.clone(), id, window, cx)).into()
            } else {
                view(id, &store, window, cx)
            };
            cx.new(|_| Holder(view))
        })
        .unwrap();
    // The width is known from the first frame on.
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    }
    cx.update_window(window.into(), |_, window, _| {
        let at: Vec<_> = ids.iter().map(|id| window.find(*id).bounds()).collect();
        let level = at.iter().all(|bounds| (bounds.center().y - at[0].center().y).abs() < px(2.0));
        (f32::from(at[0].left()), f32::from(at[at.len() - 1].right()), level)
    })
    .unwrap()
}

/// From the least size on, and where the names get shorter, the buttons are in one row beside the title.
#[test]
fn the_title_rows_buttons_fit() {
    let edit = ["board-add", "board-copy", "board-delete", "board-fade", "board-stop"];
    let show = &edit[3..];
    let cues = ["add-sound", "add-volume", "add-more", "link", "selection-mode"];
    let least = |id: PanelId, mode| id.min_size(mode).0;
    let cases = [
        (PanelId::Cues, Mode::Edit, least(PanelId::Cues, Mode::Edit), &cues[..]),
        (PanelId::Cues, Mode::Edit, FULL_ROW, &cues[..]),
        (PanelId::Soundboard, Mode::Edit, 480.0, &edit[..]),
        (PanelId::Soundboard, Mode::Edit, board::EDIT_ROW, &edit[..]),
        (PanelId::Soundboard, Mode::Show, board::SHOW_ROW, show),
    ];
    for lang in [Lang::En, Lang::De] {
        crate::i18n::testing::speak(lang);
        for (id, mode, width, ids) in cases {
            let (left, right, level) = row(id, mode, width, false, ids);
            // The titles end before 105 px.
            assert!(level && left > 105.0 && right < width - 8.0, "{lang:?} {id:?} {width}: {left}–{right}");
        }
        for (id, ids) in [(PanelId::Cues, &cues[..]), (PanelId::Soundboard, &edit[..])] {
            let width = panel_windows::min_size(id).0;
            let (left, right, level) = row(id, Mode::Edit, width, true, ids);
            // The window's own buttons follow.
            assert!(level && left > 105.0 && right < width - 100.0, "{lang:?} {id:?} window: {left}–{right}");
        }
    }
}

/// A sound cue has all the tabs there are; none is cut off at the inspector's least size.
#[test]
fn the_inspectors_tabs_fit() {
    let tabs = ["main", "sound", "effects", "flow", "trigger", "notes"];
    let ids = tabs.map(|tab| format!("inspector-tab-{tab}").leak() as &'static str);
    let width = PanelId::Inspector.min_size(Mode::Edit).0;
    for lang in [Lang::En, Lang::De] {
        crate::i18n::testing::speak(lang);
        let cue = Cue::new(CueKind::Sound(SoundCue::new("sounds/rain.wav")));
        let selected = Some(cue.id);
        let show = View { show: Show { cues: vec![cue], ..Show::default() }, ..View::default() };
        let (left, right, level) = row_of(show, selected, PanelId::Inspector, width, false, &ids);
        // (With the 12 px of a dot for a notice.)
        assert!(level && right + 12.0 <= width, "{lang:?} {width}: {left}–{right}");
    }
}
