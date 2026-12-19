//! The field that finds a cue by its text (Ctrl+F), floating over the list's top right: what is typed is looked for in
//! the numbers, titles, notes, script references and flags of the main list and its groups, whatever its case. The
//! first match from the selected cue on is shown and framed while typing, without selecting it (which may move the
//! playhead); Enter selects it, once more the next one, Shift+Enter the one before. It stays open until its × or, where
//! the settings let Esc close things, Esc.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Focusable, Role, Subscription, TestSupportExt, Window, div, px, rgb};
use jq_show::{Cue, CueId};

use crate::assets::Icon;
use crate::i18n::t;
use crate::store::{Scroll, Store, StoreEvent};
use crate::theme::{StyleExt, color, radius, shadow, space, text};
use crate::widgets::{Tip, TipExt, field_focus_visible, icon, icon_button, show_placeholder};

/// The key context of the field, by which the window's keys know it.
pub const FIND_CUE: &str = "FindCue";

pub struct FindBar {
    store: Entity<Store>,
    input: Entity<InputState>,
    /// The match shown.
    found: Option<CueId>,
    _subscriptions: Vec<Subscription>,
}

/// Whether `cue` has `wanted` (in lower case) in one of its texts.
fn has(cue: &Cue, wanted: &str) -> bool {
    let notes = crate::rich_text::plain_text(&cue.notes);
    let flag = cue.flag.as_deref().unwrap_or_default();
    [cue.number.as_str(), &cue.title, &notes, &cue.script_ref, flag]
        .iter()
        .any(|text| text.to_lowercase().contains(wanted))
}

/// The cues of `tree` that have `typed` in them; none for nothing typed.
fn matches(tree: &[&Cue], typed: &str) -> Vec<CueId> {
    let wanted = typed.trim().to_lowercase();
    if wanted.is_empty() {
        return Vec::new();
    }
    tree.iter().filter(|cue| has(cue, &wanted)).map(|cue| cue.id).collect()
}

impl FindBar {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // No context menu: the input's own speaks only its catalogue's languages.
        let input = cx.new(|cx| InputState::new(window, cx).context_menu(false));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.typed(cx),
                InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
                _ => {}
            }),
        ];
        Self { store, input, found: None, _subscriptions: subscriptions }
    }

    /// Takes the focus, what is typed selected to type over.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// The match shown.
    pub fn found(&self) -> Option<CueId> {
        self.found
    }

    fn matches(&self, cx: &App) -> Vec<CueId> {
        let typed = self.input.read(cx).value();
        let show = self.store.read(cx).show.as_ref();
        show.map(|show| matches(&show.tree(), &typed)).unwrap_or_default()
    }

    /// Shows the first match from the one shown or the selected cue on, else from the top.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let matches = self.matches(cx);
        let store = self.store.read(cx);
        let tree = store.show.as_ref().map(|show| show.tree()).unwrap_or_default();
        let place = |id: CueId| tree.iter().position(|cue| cue.id == id);
        let from = self.found.or(store.selection.selected).and_then(place);
        let next = matches.iter().copied().find(|&id| place(id) >= from);
        let next = next.or(matches.first().copied());
        self.show(next, cx);
    }

    /// Selects the match shown, or if it is selected already the next one (`forward`) or the one before, around the
    /// ends.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let matches = self.matches(cx);
        let count = matches.len();
        if count == 0 {
            return;
        }
        let at = self.found.and_then(|found| matches.iter().position(|&id| id == found));
        let selected = self.store.read(cx).selection.selected;
        let next = match at {
            None => 0,
            Some(at) if !forward => (at + count - 1) % count,
            Some(at) if selected == Some(matches[at]) => (at + 1) % count,
            Some(at) => at,
        };
        let id = matches[next];
        self.show(Some(id), cx);
        self.store.update(cx, |store, cx| store.select(Some(id), cx));
    }

    /// Shows the match `id` in the list, the groups around it open.
    fn show(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.found = id;
        if let Some(id) = id {
            self.store.update(cx, |store, cx| {
                store.open_around(id, cx);
                cx.emit(StoreEvent::Reveal(id, Scroll::Instant));
            });
        }
        cx.notify();
    }
}

impl Render for FindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        show_placeholder(&self.input, t!("find.placeholder"), window, cx);
        let focus = self.input.focus_handle(cx);
        let ring = field_focus_visible("find-focus".into(), &focus, window, cx);
        let matches = self.matches(cx);
        let at = self.found.and_then(|found| matches.iter().position(|&id| id == found));
        let typed = !self.input.read(cx).value().trim().is_empty();
        let status = match at {
            Some(at) => t!("find.count", at = at + 1, count = matches.len()),
            None if typed && matches.is_empty() => t!("find.none"),
            None => String::new(),
        };
        let step = |id: &'static str, glyph: Icon, label: String, keys: String| {
            icon_button(id, glyph, 14.0, !matches.is_empty())
                .flex_none()
                .accessibility_label(label.clone())
                .with_tip(Tip::new(label).keys(keys))
        };
        let enter = t!("key.enter");
        let before = format!("{} + {enter}", t!("key.shift"));
        div()
            .id("find-cue")
            .key_context(FIND_CUE)
            .role(Role::Search)
            .aria_label(t!("find.label"))
            .absolute()
            .top(space(12.0))
            .right(space(4.0))
            .occlude()
            .flex()
            .items_center()
            .gap(space(1.0))
            .p(space(1.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::PANEL_2))
            .shadow(shadow::lg())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .px(space(1.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(icon(Icon::MagnifyingGlass, px(14.0))),
            )
            .child(
                Input::new(&self.input)
                    .focus_bordered(ring)
                    .aria_label(t!("find.label"))
                    .h(space(8.0))
                    .w(space(56.0))
                    .rounded(radius::MD)
                    .px(space(2.5))
                    .bg(rgb(color::BACKGROUND))
                    .text_size(text::SM.size),
            )
            .child(
                div()
                    .id("find-count")
                    .w(space(20.0))
                    .flex_none()
                    .text_center()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(status)
                    .test_support(),
            )
            .child(
                step("find-prev", Icon::CaretUp, t!("find.prev"), before)
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(
                step("find-next", Icon::CaretDown, t!("find.next"), enter)
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .child(
                icon_button("find-close", Icon::X, 14.0, true)
                    .flex_none()
                    .accessibility_label(t!("common.close"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.blur(cx);
                        this.store.update(cx, |_, cx| cx.emit(StoreEvent::CloseFind));
                    })),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use jq_backend::channel::Backend;
    use jq_show::{CueKind, GroupCue, WaitCue};

    use super::*;
    use crate::model::{ShowModel, View};

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        (cue.number, cue.title) = (number.into(), title.into());
        cue
    }

    #[test]
    fn every_text_of_a_cue_is_searched() {
        let mut cues = [cue("12", "Rain"), cue("2", "Wind"), cue("3", "")];
        cues[1].notes = "after the **RA**IN".into();
        cues[2].flag = Some("rain too loud?".into());
        let tree: Vec<&Cue> = cues.iter().collect();
        let ids = cues.each_ref().map(|cue| cue.id);
        assert_eq!(matches(&tree, " rain "), ids);
        assert_eq!(matches(&tree, "2"), ids[..2]);
        assert_eq!(matches(&tree, "  "), []);
    }

    /// Typing shows the match without selecting it, its group opened; Enter selects it and then the next ones around.
    #[gpui_kit::test]
    fn typing_shows_and_enter_selects(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let inner = cue("1.1", "Rain inside");
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
        let last = cue("2", "Rain");
        let mut view = View::default();
        view.show.cues = vec![group.clone(), last.clone()];
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| FindBar::new(store, window, cx)
        });
        let mut now = |typed: &str, key: Option<&str>| {
            cx.update_window(window.into(), |root, window, cx| {
                root.downcast::<FindBar>().unwrap().update(cx, |find, cx| find.focus(window, cx));
                window.render_frame(cx);
                if !typed.is_empty() {
                    window.input(typed, cx);
                }
                if let Some(key) = key {
                    window.press(key, cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            let found = window.update(cx, |find, _, _| find.found()).unwrap();
            (found, store.read_with(cx, |store, _| store.selection.selected))
        };
        assert_eq!(now("rain", None), (Some(inner.id), None));
        assert_eq!(now("", Some("enter")), (Some(inner.id), Some(inner.id)));
        assert_eq!(now("", Some("enter")), (Some(last.id), Some(last.id)));
        assert_eq!(now("", Some("enter")), (Some(inner.id), Some(inner.id)), "around");
        assert_eq!(now("", Some("shift-enter")), (Some(last.id), Some(last.id)));
        assert_eq!(now("snow", None), (None, Some(last.id)));
        assert!(store.read_with(cx, |store, _| store.is_open(group.id)));
    }
}
