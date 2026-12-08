//! About jQ Player and its licences (`AboutDialog.svelte`, from the app menu and the start screen; it opens without a
//! show as well): the icon, name, version, tagline and copyright, the licence paragraph with the source's address,
//! and two tabs: the GNU GPL v3's text and the libraries used, grouped by section, each unfolding its licence texts.
//!
//! The licence data is `licenses.json` (made by `node scripts/licenses.mjs`), embedded and read off the UI thread the
//! first time the dialog opens, as the web UI loaded it only then.
//!
//! The update check is its button and status line (`update` module): checking, up to date, a newer version with
//! "Install and restart", the download's progress, or why it failed.

use std::sync::OnceLock;
use std::time::Duration;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::base::SelectableText;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, DismissEvent, Entity, EventEmitter, Font, FontWeight,
    InteractiveText, MouseButton, Pixels, Render, Role, ScrollHandle, SharedString, StyledText, Subscription,
    TestSupportExt, TextRun, UnderlineStyle, Window, div, img, px, radians, rgb,
};
use serde::Deserialize;

use crate::assets::{APP_ICON, Icon};
use crate::errors::detail_text;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, space, text};
use crate::update::{UpdateState, Updater};
use crate::widgets::{
    DialogView, HoverBar, baseline, close_button, dialog_body, dialog_box, dialog_footer, dialog_header,
    ghost, hint, icon, outline, outline_content, primary, tracked,
};

/// Where the source code is (`SOURCE`).
const SOURCE: &str = "https://github.com/jnklman/jq-player";
/// `max-w-160`, `h-168`.
const WIDTH: f32 = 640.0;
const HEIGHT: f32 = 672.0;

const LICENSES_JSON: &str = include_str!("../../licenses.json");

/// `licenses.json`: the GPL's text, the sections of packages and every licence text once.
#[derive(Deserialize)]
pub struct Licenses {
    gpl: usize,
    sections: Vec<Section>,
    texts: Vec<String>,
}

#[derive(Deserialize)]
struct Section {
    id: String,
    title: String,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    license: Option<String>,
    repository: Option<String>,
    note: Option<String>,
    texts: Vec<usize>,
}

static LICENSES: OnceLock<Option<Licenses>> = OnceLock::new();

impl Licenses {
    fn gpl(&self) -> &str {
        self.texts.get(self.gpl).map_or("", String::as_str)
    }

    fn count(&self) -> usize {
        self.sections.iter().map(|section| section.packages.len()).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Gpl,
    Third,
}

pub struct AboutDialog {
    store: Entity<Store>,
    updater: Entity<Updater>,
    tab: Tab,
    /// The package whose licence texts are unfolded (section, index).
    unfolded: Option<(usize, usize)>,
    /// The pointer is on the source's address.
    source_hovered: bool,
    close: gpui_kit::FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _activation: Subscription,
    _updates: Subscription,
}

impl EventEmitter<DismissEvent> for AboutDialog {}

impl AboutDialog {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updater = Updater::global(cx);
        if LICENSES.get().is_none() {
            // About 1 MB of JSON: off the UI thread, once.
            let parse = cx.background_spawn(async {
                LICENSES.get_or_init(|| serde_json::from_str(LICENSES_JSON).ok());
            });
            cx.spawn(async move |this, cx| {
                parse.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        Self {
            _updates: cx.observe(&updater, |_, _, cx| cx.notify()),
            store,
            updater,
            tab: Tab::Gpl,
            unfolded: None,
            source_hovered: false,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            // The pointer leaves without a move GPUI reports when another window comes to the front (the browser
            // the link opened): the link's hover ends with the window's activation.
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.unhover_source(cx);
                }
            }),
        }
    }

    /// "Check for updates" (`variant="outline"`, `ml-auto shrink-0 self-start`), disabled while checking or
    /// installing.
    fn check_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.updater.read(cx).state;
        let busy = matches!(state, UpdateState::Checking | UpdateState::Installing(_));
        let label = if *state == UpdateState::Checking { t!("update.checking") } else { t!("update.check") };
        outline("about-update-check", !busy)
            .flex_none()
            .min_h(space(8.0))
            .px(space(3.0))
            .accessibility_label(label.clone())
            .on_click(cx.listener(|_, _, _, cx| crate::update::check(cx).detach()))
            .child(outline_content().child(label))
    }

    /// The update's status line above the head (`role="status"`), while there is something to say.
    fn update_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.updater.read(cx).state.clone();
        let spinner = |cx: &App| {
            let spinner = icon(Icon::CircleNotch, px(16.0)).text_color(rgb(color::PRIMARY));
            if cx.reduce_motion() {
                spinner.into_any_element()
            } else {
                spinner
                    .with_animation(
                        "about-update-spin",
                        Animation::new(Duration::from_secs(1)).repeat(),
                        |icon, progress| icon.rotate(radians(progress * std::f32::consts::TAU)),
                    )
                    .into_any_element()
            }
        };
        let (symbol, message, failed) = match &state {
            UpdateState::Idle => return None,
            UpdateState::Checking => (spinner(cx), t!("update.checking"), false),
            UpdateState::Current => (
                icon(Icon::CheckCircle, px(16.0)).text_color(rgb(color::GO)).into_any_element(),
                t!("update.current"),
                false,
            ),
            UpdateState::Available(version) => (
                icon(Icon::ArrowCircleUp, px(16.0)).text_color(rgb(color::PRIMARY)).into_any_element(),
                t!("update.available", version = version),
                false,
            ),
            UpdateState::Installing(percent) => (
                spinner(cx),
                match percent {
                    Some(percent) => t!("update.downloading", percent = percent),
                    None => t!("update.installing"),
                },
                false,
            ),
            UpdateState::Failed(error) => {
                (icon(Icon::Warning, px(16.0)).into_any_element(), detail_text(error), true)
            }
        };
        let (foreground, border) =
            if failed { (color::STOP_SOFT, color::STOP_LINE) } else { (color::FG_2, color::BORDER) };
        let install = matches!(state, UpdateState::Available(_)).then(|| {
            let store = self.store.clone();
            primary("about-update-install")
                .flex_none()
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(t!("update.install"))
                .on_click(move |_, _, cx| crate::update::install(&store, cx))
                .child(outline_content().child(t!("update.install")))
        });
        Some(
            div()
                .id("about-update")
                .role(Role::Status)
                .aria_value(message.clone())
                .m(space(2.0))
                .mb_0()
                .flex()
                .flex_none()
                .items_center()
                .gap(space(3.0))
                .rounded(crate::theme::radius::SM)
                .border_1()
                .border_color(rgb(border))
                .bg(rgb(color::PANEL_2))
                .px(space(4.0))
                .py(space(2.0))
                .text_size(px(13.0))
                .line_height(px(13.0 * 1.5))
                .text_color(rgb(foreground))
                .child(div().flex_none().flex().child(symbol))
                .child(div().min_w_0().flex_grow(1.0).child(message))
                .children(install)
                .test_support()
                .into_any_element(),
        )
    }

    fn unhover_source(&mut self, cx: &mut Context<Self>) {
        if self.source_hovered {
            self.source_hovered = false;
            cx.notify();
        }
    }

    fn licenses() -> Option<&'static Licenses> {
        LICENSES.get().and_then(Option::as_ref)
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.scroll.set_offset(gpui_kit::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    /// The icon beside the name ("jQ" `text-[28px] font-extrabold tracking-tight`, "Player" `text-xl text-fg-2` and
    /// the version `ml-1 font-mono text-xs text-muted-foreground` on one baseline, `gap-2 leading-none`), the tagline
    /// (`text-[13px] text-fg-2`) and the copyright (`hint`). The product's name is not a text of the catalogs.
    fn title(window: &Window) -> impl IntoElement {
        let (big, middle, small) = (px(28.0), text::XL.size, text::XS.size);
        let heavy = Font { weight: FontWeight::EXTRA_BOLD, ..gpui_kit::font(font::SANS) };
        let top = baseline(window, "jQ", font::SANS, big, big);
        let player = top - baseline(window, "Player", font::SANS, middle, middle);
        let version = t!("about.version", version = env!("CARGO_PKG_VERSION"));
        let below = top - baseline(window, &version, font::MONO, small, small);
        let name = div()
            .flex()
            .items_start()
            .gap(space(2.0))
            .child(div().text_color(rgb(color::FG)).child(tracked(
                "jQ",
                heavy,
                big,
                big,
                big * -0.025,
                window,
            )))
            .child(
                div()
                    .mt(player)
                    .text_size(middle)
                    .line_height(middle)
                    .text_color(rgb(color::FG_2))
                    .child("Player"),
            )
            .child(
                div()
                    .id("about-version")
                    .mt(below)
                    .ml(space(1.0))
                    .font_family(font::MONO)
                    .text_size(small)
                    .line_height(small)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(version)
                    .test_support(),
            );
        div().flex().items_center().gap(space(4.0)).child(img(APP_ICON).flex_none().size(space(16.0))).child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(space(1.0))
                .child(name)
                .child(
                    div().text(text::arbitrary(13.0)).text_color(rgb(color::FG_2)).child(t!("about.tagline")),
                )
                .child(hint("© 2026 Julius Henkelmann")),
        )
    }

    /// `text-[13px] leading-normal text-fg-2`, the source's address in the monospaced font. Unlike the web UI, where
    /// it is plain selectable text, the address is a link here (`text-primary`, underlined while hovered) that opens
    /// in the system's browser.
    fn license_text(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let before = format!("{} {} ", t!("about.license_text"), t!("about.source"));
        let run = |len: usize, family: &'static str, foreground: u32, underline: bool| TextRun {
            len,
            font: gpui_kit::font(family),
            color: rgb(foreground).into(),
            background_color: None,
            underline: underline.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(rgb(color::PRIMARY).into()),
                wavy: false,
            }),
            strikethrough: None,
        };
        let runs = vec![
            run(before.len(), font::SANS, color::FG_2, false),
            run(SOURCE.len(), font::MONO, color::PRIMARY, self.source_hovered),
            run(1, font::SANS, color::FG_2, false),
        ];
        let link = before.len()..before.len() + SOURCE.len();
        let hover = link.clone();
        let text = StyledText::new(format!("{before}{SOURCE}.")).with_runs(runs);
        let (this, clicked) = (cx.weak_entity(), cx.weak_entity());
        div().text_size(px(13.0)).line_height(px(13.0 * 1.5)).text_color(rgb(color::FG_2)).child(
            InteractiveText::new("about-source", text)
                .on_click(vec![link], move |_, _, cx| {
                    cx.open_url(SOURCE);
                    let _ = clicked.update(cx, |this, cx| this.unhover_source(cx));
                })
                .on_hover(move |at, _, _, cx| {
                    let hovered = at.is_some_and(|at| hover.contains(&at));
                    let _ = this.update(cx, |this, cx| {
                        if this.source_hovered != hovered {
                            this.source_hovered = hovered;
                            cx.notify();
                        }
                    });
                }),
        )
    }

    /// The tab buttons: the open one `variant="default"`, the other `ghost` (`min-h-8 px-3`).
    fn tab_button(&self, id: &'static str, tab: Tab, label: String, cx: &mut Context<Self>) -> AnyElement {
        let open = self.tab == tab;
        let button = if open { primary(id) } else { ghost(id, true) };
        button
            .min_h(space(8.0))
            .px(space(3.0))
            .toggled(open)
            .accessibility_label(label.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
            .child(outline_content().child(label))
            .into_any_element()
    }

    /// A licence text (`pre`): `font-mono text-[11px] leading-snug whitespace-pre-wrap text-fg-2 select-text`.
    fn pre(id: impl Into<gpui_kit::ElementId>, text_: &str) -> impl IntoElement {
        div()
            .font_family(font::MONO)
            .text_size(px(11.0))
            .line_height(px(11.0 * 1.375))
            .text_color(rgb(color::FG_2))
            .cursor_text()
            .child(SelectableText::new(id, SharedString::from(text_.to_owned())))
    }

    fn libraries(&self, licenses: &Licenses, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let semibold = Font { weight: FontWeight::SEMIBOLD, ..gpui_kit::font(font::SANS) };
        let mut children = vec![
            div().px(space(4.0)).pt(space(3.0)).child(hint(t!("about.libraries_text"))).into_any_element(),
        ];
        for (s, section) in licenses.sections.iter().enumerate() {
            // `text-xs font-semibold tracking-wide text-muted-foreground uppercase`.
            let (size, line) = (text::XS.size, text::XS.line);
            let title = section.title.to_uppercase();
            children.push(
                div()
                    .id(SharedString::from(format!("about-section-{}", section.id)))
                    .px(space(4.0))
                    .pt(space(4.0))
                    .pb(space(1.5))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(tracked(&title, semibold.clone(), size, line, size * 0.025, window))
                    .into_any_element(),
            );
            for (p, package) in section.packages.iter().enumerate() {
                children.push(self.package(s, p, p == 0, package, licenses, cx).into_any_element());
            }
        }
        children
    }

    fn package(
        &self,
        s: usize,
        p: usize,
        first: bool,
        package: &Package,
        licenses: &Licenses,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.unfolded == Some((s, p));
        let license = package.license.clone().unwrap_or_else(|| t!("about.unknown_license"));
        let muted = rgb(color::MUTED_FOREGROUND);
        // `flex w-full items-baseline gap-3 px-4 py-1.5 text-left text-[13px] hover:bg-hover`.
        let summary = BaseButton::new(("about-package", s * 10_000 + p))
            .accessibility_label(format!("{} {}", package.name, package.version))
            .aria_expanded(open)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.unfolded = if open { None } else { Some((s, p)) };
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex()
            .w_full()
            .items_end()
            .gap(space(3.0))
            .px(space(4.0))
            .py(space(1.5))
            .cursor_pointer()
            .text_size(px(13.0))
            .line_height(px(13.0 * 1.5))
            .hover(|style| style.bg(rgb(color::HOVER)))
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(package.name.clone()))
            .child(
                div()
                    .flex_none()
                    .pb(px(1.5))
                    .font_family(font::MONO)
                    .text_size(px(11.0))
                    .line_height(px(11.0 * 1.5))
                    .text_color(muted)
                    .child(package.version.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .ml_auto()
                    .pl(space(3.0))
                    .pb(px(1.0))
                    .text(text::XS)
                    .text_color(muted)
                    .child(license),
            );
        let details = open.then(|| {
            div()
                .id("about-package-details")
                .flex()
                .flex_col()
                .gap(space(2.0))
                .bg(alpha(color::BACKGROUND, 0.4))
                .px(space(4.0))
                .py(space(2.0))
                .children(package.repository.as_ref().map(|repository| {
                    div().font_family(font::MONO).text_size(px(11.0)).text_color(muted).cursor_text().child(
                        SelectableText::new("about-repository", SharedString::from(repository.clone())),
                    )
                }))
                .children(package.note.as_ref().map(|note| hint(note.clone())))
                .children(package.texts.iter().enumerate().map(|(i, &text_)| {
                    Self::pre(("about-package-text", i), licenses.texts.get(text_).map_or("", String::as_str))
                }))
                .test_support()
        });
        div()
            .when(!first, |this| this.border_t_1().border_color(rgb(color::LINE)))
            .child(summary)
            .children(details)
    }
}

impl DialogView for AboutDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("about.title").into()
    }

    fn initial_focus(&self, _: &App) -> gpui_kit::FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for AboutDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let licenses = Self::licenses();
        let count = licenses.map_or(0, Licenses::count);
        let head = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(space(3.0))
            .border_b_1()
            .border_color(rgb(color::BORDER))
            .p(space(4.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(space(4.0))
                    .child(div().flex_1().min_w_0().child(Self::title(window)))
                    .child(self.check_button(cx)),
            )
            .child(self.license_text(cx))
            .child(
                div()
                    .flex()
                    .gap(space(1.5))
                    .child(self.tab_button("about-tab-gpl", Tab::Gpl, "GNU GPL v3".into(), cx))
                    .child(self.tab_button(
                        "about-tab-libraries",
                        Tab::Third,
                        t!("about.libraries", count = count),
                        cx,
                    )),
            );
        let content = match (self.tab, licenses) {
            (_, None) => div().into_any_element(),
            (Tab::Gpl, Some(licenses)) => div()
                .id("about-gpl")
                .p(space(4.0))
                .child(Self::pre("about-gpl-text", licenses.gpl()))
                .test_support()
                .into_any_element(),
            (Tab::Third, Some(licenses)) => div()
                .id("about-libraries")
                .flex()
                .flex_col()
                .children(self.libraries(licenses, window, cx))
                .test_support()
                .into_any_element(),
        };
        let body =
            dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx).flex_1();
        let height: Pixels = px(HEIGHT).min(window.viewport_size().height - space(4.0) * 2.0);
        dialog_box("about-dialog", px(WIDTH), window)
            .h(height)
            .child(
                dialog_header(t!("about.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .children(self.update_line(cx))
            .child(head)
            .child(body)
            .child(
                dialog_footer().child(
                    primary("about-done")
                        .min_h(space(8.0))
                        .px(space(3.0))
                        .accessibility_label(t!("common.close"))
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                        .child(outline_content().child(t!("common.close"))),
                ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;

    #[test]
    fn the_licence_data_reads() {
        let licenses: Licenses = serde_json::from_str(LICENSES_JSON).unwrap();
        assert!(licenses.gpl().contains("GNU GENERAL PUBLIC LICENSE"));
        assert!(licenses.count() > 0);
        let texts = licenses.texts.len();
        assert!(
            licenses.sections.iter().flat_map(|s| &s.packages).flat_map(|p| &p.texts).all(|&i| i < texts),
            "every package's texts exist"
        );
    }

    fn open(cx: &mut TestAppContext) -> gpui_kit::WindowHandle<AboutDialog> {
        crate::theme::init_test(cx);
        let (tx, _) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(jq_backend::channel::Backend::new(tx), None));
        cx.add_window(|window, cx| AboutDialog::new(store, window, cx))
    }

    /// No status line until there is something to say; a newer version offers to install it, which a copy not
    /// installed from a release refuses, saying why.
    #[gpui_kit::test]
    fn the_update_line_offers_and_refuses(cx: &mut TestAppContext) {
        let window = open(cx);
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("about-update").is_none());
            assert!(window.try_find("about-update-check").is_some());
            let updater = Updater::global(cx);
            updater.update(cx, |this, cx| {
                this.state = UpdateState::Available("9.9.9".into());
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("about-update").is_some());
            window.click("about-update-install", cx);
            window.render_frame(cx);
            assert!(window.try_find("about-update-install").is_none());
            assert!(matches!(Updater::global(cx).read(cx).state, UpdateState::Failed(_)));
        })
        .unwrap();
    }

    /// The GPL first; the libraries tab lists the packages, a press unfolds one's licence texts and another folds it.
    #[gpui_kit::test]
    fn shows_the_gpl_and_unfolds_a_library(cx: &mut TestAppContext) {
        let window = open(cx);
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("about-gpl").is_some());
            window.click("about-tab-libraries", cx);
            window.render_frame(cx);
            assert!(window.try_find("about-gpl").is_none());
            assert!(window.try_find("about-libraries").is_some());
            window.click(("about-package", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("about-package-details").is_some());
            window.click(("about-package", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("about-package-details").is_none());
        })
        .unwrap();
    }
}
