//! The start screen while no show is open: the app's name and icon, "Open show …" in GO's look, "Create new
//! show …" (its dialog asks for the rest), the shows opened last and the links to redundancy and About. A strip at the top
//! is the title bar with the settings and the window's buttons. On start it asks once whether to open the last show, if the
//! start offers it (`startup::plan`: the settings ask, the last start crashed with it, or it could not be opened).

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, Font, FontWeight, ScrollHandle, SharedString, StyledText, Subscription, TestSupportExt,
    TextRun, Window, div, img, px, rgb,
};
use jq_show::SHOW_FILE_EXTENSION;

use crate::assets::{APP_ICON, Icon};
use crate::dialogs::DialogKind;
use crate::dialogs::question::{Answer, Ask};
use crate::dialogs::settings::SettingsTab;
use crate::header::drag::{Moving, title_bar};
use crate::header::window_controls::window_controls;
use crate::i18n::t;
use crate::panels::cues::entries::ctrl;
use crate::redundancy::RedundancyStatus;
use crate::shows;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Look, Side, Tip, TipExt, baseline, button, ghost, ledge_button, link, native_scrollbar, pill_button,
    primary, scroll_scope, smooth_wheel, tracked,
};

/// The panel's width.
const WIDTH: f32 = 460.0;
/// The height of a show of the list, and how many show before it scrolls (they fit the smallest window).
const RECENT_HEIGHT: f32 = 44.0;
const RECENT_SHOWN: usize = 4;

pub struct Welcome {
    store: Entity<Store>,
    /// The state of the two computers, beside the window's buttons: a backup often waits here for the primary's show.
    redundancy: Entity<RedundancyStatus>,
    /// The strip at the top moves the window.
    moving: Moving,
    /// Where the list of the shows opened last scrolls.
    recent: ScrollHandle,
    _observe: Subscription,
}

/// The intro's text before and after the show file's extension (`welcome.intro` split at `{ext}`).
fn intro() -> (String, String) {
    let intro = t!("welcome.intro");
    match intro.split_once("{ext}") {
        Some((before, after)) => (before.to_owned(), after.to_owned()),
        None => (intro, String::new()),
    }
}

impl Welcome {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe_in(&store, window, |this, _, window, cx| {
            this.offer_last(window, cx);
            cx.notify();
        });
        let mut this = Self {
            redundancy: cx.new(|cx| RedundancyStatus::new(store.clone(), cx)),
            store,
            moving: Moving::default(),
            recent: ScrollHandle::new(),
            _observe: observe,
        };
        this.offer_last(window, cx);
        this
    }

    /// Asks once whether to open the show the start offers, while no show is open; "Open" opens it in place of none.
    fn offer_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if store.show.is_some() || store.startup_offer.is_none() {
            return;
        }
        let Some(path) = self.store.update(cx, |store, _| store.startup_offer.take()) else {
            return;
        };
        let ask = Ask {
            title: t!("welcome.open_last"),
            text: path.display().to_string(),
            answers: vec![Answer::focused(t!("welcome.open")), Answer::new(t!("welcome.not_now"))],
            escape: Some(1),
        };
        let answer = self.store.update(cx, |store, cx| store.ask(ask, cx));
        let store = self.store.clone();
        cx.spawn_in(window, async move |_, cx| {
            if answer.await == Some(0) {
                let _ = cx.update(|window, cx| shows::open_show_file(&store, path, window, cx));
            }
        })
        .detach();
    }

    /// The 80 px icon beside the name ("jQ" in extra bold 40 px, "Player" in 28 px `fg_2`, both tracked tight, on one
    /// baseline) and the tagline under it (13 px, `muted_foreground`, behind an 8 px dot in GO's colour). The product's
    /// name is not a text of the catalogs.
    fn title(&self, window: &Window) -> impl IntoElement {
        let (big, small) = (px(40.0), px(28.0));
        let heavy = Font { weight: FontWeight::EXTRA_BOLD, ..gpui_kit::font(font::SANS) };
        let light = Font { weight: FontWeight::NORMAL, ..gpui_kit::font(font::SANS) };
        let drop = baseline(window, "jQ", font::SANS, big, big)
            - baseline(window, "Player", font::SANS, small, small);
        let name = div()
            .flex()
            .items_start()
            .gap(space(2.5))
            .child(div().text_color(rgb(color::FG)).child(tracked("jQ", heavy, big, big, px(-1.5), window)))
            .child(div().mt(drop).text_color(rgb(color::FG_2)).child(tracked(
                "Player",
                light,
                small,
                small,
                px(-0.75),
                window,
            )));
        let tagline = div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .text_size(px(13.0))
            .line_height(px(13.0 * 20.0 / 14.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(div().flex_none().size(space(2.0)).rounded(radius::FULL).bg(rgb(color::GO)))
            .child(t!("welcome.tagline"));
        div()
            .flex()
            .items_center()
            .gap(space(5.0))
            .child(img(APP_ICON).flex_none().size(space(20.0)))
            .child(div().flex().flex_col().gap(space(2.0)).child(name).child(tagline))
    }

    /// A hint, the extension (`.jqshow`) in the monospaced font.
    fn intro(&self) -> impl IntoElement {
        let (before, after) = intro();
        let extension = format!(".{SHOW_FILE_EXTENSION}");
        let run = |len: usize, family: &'static str| TextRun {
            len,
            font: gpui_kit::font(family),
            color: rgb(color::MUTED_FOREGROUND).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = vec![
            run(before.len(), font::SANS),
            run(extension.len(), font::MONO),
            run(after.len(), font::SANS),
        ];
        let whole: SharedString = format!("{before}{extension}{after}").into();
        div()
            .text(text::XS)
            .line_height(px(12.0 * 1.5))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(StyledText::new(whole).with_runs(runs))
    }

    /// The shows opened last, each with its folder and × to take it off the list, under their heading with "Clear
    /// list"; nothing without any.
    fn recent(&self, can_open: bool, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let shows = self.store.read(cx).recent_shows();
        if shows.is_empty() {
            return None;
        }
        let height = px(RECENT_HEIGHT) * shows.len().min(RECENT_SHOWN) as f32;
        let muted = rgb(color::MUTED_FOREGROUND);
        let rows: Vec<_> = shows
            .into_iter()
            .enumerate()
            .map(|(at, show)| {
                let folder =
                    show.path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
                let remove_label = t!("recent.remove_show", name = show.name);
                let (open_path, remove_path) = (show.path.clone(), show.path);
                let open = button(("welcome-recent", at), color::FG, Some(color::HOVER))
                    .accessibility_label(format!("{}, {folder}", show.name))
                    .disabled(!can_open)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .justify_start()
                    .rounded(radius::MD)
                    .px(space(2.5))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        shows::open_show_file(&this.store, open_path.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .text_left()
                            .font_weight(FontWeight::NORMAL)
                            .child(div().truncate().text(text::arbitrary(13.0)).child(show.name))
                            .child(
                                div().truncate().text(text::arbitrary(11.0)).text_color(muted).child(folder),
                            ),
                    );
                let remove = ghost(("welcome-forget", at), true)
                    .with_icon(Icon::X, 14.0, remove_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| store.forget_show(&remove_path, cx))
                    }))
                    .with_tip(Tip::new(t!("recent.remove")));
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space(1.0))
                    .h(px(RECENT_HEIGHT))
                    .pr(space(2.0))
                    .child(open)
                    .child(remove)
            })
            .collect();
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .text(text::XS)
            .text_color(muted)
            .child(t!("recent.shows"))
            .child(link("welcome-clear-recent", t!("recent.clear"), text::XS, true).on_click(
                cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.clear_recent_shows(cx))),
            ));
        let list = div()
            .relative()
            .h(height)
            .child(smooth_wheel("welcome-recent-wheel", &self.recent))
            .child(scroll_scope(
                &self.recent,
                div()
                    .id("welcome-recent-list")
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.recent)
                    .children(rows),
            ))
            .children(native_scrollbar(&self.recent));
        Some(div().flex().flex_col().gap(space(1.5)).child(heading).child(list))
    }
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let (opening, operated) = (store.opening, store.operated());
        let can_open = operated && !opening;
        let open_label = if opening { t!("appmenu.opening") } else { t!("appmenu.open") };
        // A GO-coloured button, 44 px high, bold `text::SM`.
        let open = ledge_button(
            "welcome-open",
            Look::GO,
            open_label.clone(),
            can_open,
            false,
            radius::LG,
            window,
            cx,
        )
        .flex()
        .items_center()
        .justify_center()
        .min_h(space(11.0))
        .px(space(3.0))
        .text(text::SM)
        .on_click({
            let store = self.store.clone();
            move |_, window, cx| shows::open_show(&store, window, cx)
        })
        .child(open_label);
        let create = primary("welcome-create")
            .min_h(space(10.0))
            .px(space(3.0))
            .text_size(px(13.0))
            .accessibility_label(t!("welcome.create"))
            .disabled(!can_open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.store.update(cx, |store, cx| store.open_dialog(DialogKind::NewShow, cx))
            }))
            .child(t!("welcome.create"));
        let to_dialog = |id: &'static str, label: String, kind: DialogKind| {
            let store = self.store.clone();
            link(id, label, text::XS, true)
                .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(kind, cx)))
        };
        // A backup often has no show of its own: what is set about the two computers is reached from here too.
        let redundancy = DialogKind::Settings(Some(SettingsTab::Redundancy));
        let about = div()
            .flex()
            .justify_center()
            .gap(space(5.0))
            .child(to_dialog("welcome-redundancy", t!("settings.tab.redundancy"), redundancy))
            .child(to_dialog("welcome-about", t!("welcome.about"), DialogKind::About));
        let panel = div()
            .flex()
            .flex_col()
            .gap(space(4.0))
            .w_full()
            .max_w(px(WIDTH))
            .p(space(7.0))
            .rounded(radius::XL)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL))
            .child(self.title(window))
            .child(self.intro())
            .child(open)
            .child(create)
            .children(self.recent(can_open, cx))
            .child(about);
        // As in the header of a show.
        let settings = pill_button("welcome-settings", Icon::GearSix)
            .accessibility_label(t!("header.settings"))
            .with_tip(Tip::new(t!("header.settings")).keys(ctrl(",")).side(Side::Bottom))
            .on_click(cx.listener(|this, _, _, cx| {
                this.store.update(cx, |store, cx| store.open_dialog(DialogKind::Settings(None), cx))
            }));
        // The title bar along the top, empty but for the state of the two computers, the settings and the window's buttons.
        let controls = window_controls(&self.store, window.is_maximized(), window, cx);
        let strip = title_bar(div().id("welcome-title"), &self.moving)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .px(space(5.0))
            .py(space(3.0))
            .items_center()
            .child(div().flex_1().min_w_0().self_stretch())
            .when(RedundancyStatus::shown(self.store.read(cx)), |this| {
                this.child(div().flex().min_w_0().occlude().child(self.redundancy.clone()))
            })
            .child(div().flex().flex_none().ml(space(3.5)).occlude().child(settings))
            .child(controls);
        // The panel in the window's middle.
        div()
            .id("welcome")
            .relative()
            .flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .p(space(4.0))
            .child(panel)
            .child(strip)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_intro_is_split_at_the_extension() {
        let (before, after) = intro();
        assert!(!before.is_empty());
        assert!(!before.contains("{ext}") && !after.contains("{ext}"));
    }
}
