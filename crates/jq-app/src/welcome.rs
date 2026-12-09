//! The start screen while no show is open (`Welcome.svelte`): the app's name and icon, "Open show …" in GO's look,
//! a new show's name with "a folder of its own" and "Create new show …", and the link to About. A strip at the top is
//! the title bar with the window's buttons. On start it asks once whether to open the last show, if the start offers
//! it (`startup_show`: the settings ask, the last start crashed with it, or it could not be opened).

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, Font, FontWeight, SharedString, StyledText, Subscription, TestSupportExt, TextRun,
    Window, div, img, px, rgb,
};
use jq_show::SHOW_FILE_EXTENSION;

use crate::assets::APP_ICON;
use crate::dialogs::DialogKind;
use crate::dialogs::question::{Answer, Ask};
use crate::header::drag::{Moving, title_bar};
use crate::header::window_controls::window_controls;
use crate::i18n::t;
use crate::shows;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{Look, baseline, checkbox, field, ledge_button, link, primary, text_input, tracked};

/// The panel's width (`max-w-115`).
const WIDTH: f32 = 460.0;

pub struct Welcome {
    store: Entity<Store>,
    name: Entity<InputState>,
    /// The new show gets a folder of its own.
    create_folder: bool,
    /// The strip at the top moves the window.
    moving: Moving,
    _subscriptions: Vec<Subscription>,
}

/// The new show can be created: a name, and no show being opened (`canCreate`).
pub fn can_create(name: &str, opening: bool) -> bool {
    !name.trim().is_empty() && !opening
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("welcome.show_name")));
        let subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.offer_last(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let mut this = Self {
            store,
            name,
            create_folder: true,
            moving: Moving::default(),
            _subscriptions: subscriptions,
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

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if can_create(&name, self.store.read(cx).opening) {
            shows::new_show(&self.store, name, self.create_folder, window, cx);
        }
    }

    /// `flex items-center gap-5`: the icon (`size-20`) beside the name (`text-[40px] font-extrabold
    /// tracking-[-1.5px]` "jQ" and `text-[28px] font-normal tracking-[-0.75px] text-fg-2` "Player" on one baseline,
    /// `gap-2.5 leading-none`) and the tagline under it (`text-[13px] text-muted-foreground` behind a `size-2` dot in
    /// GO's colour). The product's name is not a text of the catalogs.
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

    /// `hint leading-normal`, the extension (`.jqshow`) in the monospaced font.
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
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let opening = self.store.read(cx).opening;
        let typed = self.name.read(cx).value().to_string();
        let creatable = can_create(&typed, opening);
        let open_label = if opening { t!("appmenu.opening") } else { t!("appmenu.open") };
        // `variant="go" min-h-11 text-sm font-bold`, the default size's `px-3`.
        let open = ledge_button(
            "welcome-open",
            Look::GO,
            open_label.clone(),
            !opening,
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
        let name =
            field(t!("shows.new_title"), text_input(&self.name, false).aria_label(t!("shows.new_title")));
        let own_folder =
            checkbox("welcome-own-folder", self.create_folder, false, t!("welcome.own_folder"), {
                let this = cx.entity().downgrade();
                move |checked, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.create_folder = checked;
                        cx.notify();
                    });
                }
            });
        let create = primary("welcome-create")
            .min_h(space(10.0))
            .px(space(3.0))
            .text_size(px(13.0))
            .accessibility_label(t!("welcome.create"))
            .disabled(!creatable)
            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))
            .child(t!("welcome.create"));
        let about = div().flex().justify_center().child(
            link("welcome-about", t!("welcome.about"), text::XS, true).on_click(cx.listener(
                |this, _, _, cx| this.store.update(cx, |store, cx| store.open_dialog(DialogKind::About, cx)),
            )),
        );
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(2.0))
                    .pt(space(4.0))
                    .border_t_1()
                    .border_color(rgb(color::LINE))
                    .child(name)
                    .child(own_folder)
                    .child(create),
            )
            .child(about);
        // `fixed inset-x-0 top-0 flex px-5 py-3`: the title bar, empty but for the window's buttons.
        let controls = window_controls(&self.store, window.is_maximized(), window, cx);
        let strip = title_bar(div().id("welcome-title"), &self.moving)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .px(space(5.0))
            .py(space(3.0))
            .child(div().flex_1().min_w_0().self_stretch())
            .child(controls);
        // `grid h-full place-items-center p-4`.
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
    fn a_show_needs_a_name_and_no_other_being_opened() {
        assert!(can_create("Hamlet", false));
        assert!(!can_create("  ", false));
        assert!(!can_create("Hamlet", true));
    }

    #[test]
    fn the_intro_is_split_at_the_extension() {
        let (before, after) = intro();
        assert!(!before.is_empty());
        assert!(!before.contains("{ext}") && !after.contains("{ext}"));
    }
}
