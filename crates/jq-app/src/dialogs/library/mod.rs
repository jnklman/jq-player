//! The cue libraries' presets to pick one from and insert it at a place (opened by "From the library …" of the add
//! menus): on the left the scopes (all presets, recently used, favorites, each library with its categories) with their
//! counts; in the middle the search field and the presets found (the search looks through everything, the scope only
//! narrows an empty search), a star to mark favorites; on the right the picked preset's title (filled in with the
//! parameters), library and category, description, its parameters ([`PresetParams`]), the device an OSC preset sends to
//! and "Insert". Up and Down move through the list from the search field, Enter inserts, as does a double click.
//!
//! The list is one Tab stop (Up, Down, Home, End move the pick in it, Enter inserts; the picked row shows the ring),
//! and only the picked row's star follows it.
//!
//! Recently used is the scope at first once there are some; the first preset shown is picked whenever the picked
//! one is not shown. Show mode locks inserting (with its tooltip), as do parameters that cannot be used.

pub mod editor;
pub mod import;
pub mod languages;
pub mod params;
pub mod save_preset;

use std::collections::HashMap;
use std::time::Instant;

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, MouseButton, Render, Role, ScrollHandle, SharedString, Subscription,
    TestSupportExt, Window, div, px, rgb,
};
use jq_backend::library::{Prefs, PresetKey};
use jq_library::Library;
use uuid::Uuid;

use super::edit::after_typing;
use crate::assets::Icon;
use crate::commands::{self, Place};
use crate::i18n::t;
use crate::layout::Mode;
use crate::library::{
    Entry, Values, entries_for, entries_of, loaded, localized, offered_ids, param_values, preset_title,
    problem_count, search,
};
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, Tip, TipExt, button, close_button, dialog_box, dialog_header, focus_outline, ghost,
    hint, icon, keyboard_input, link, outline_content, primary, scroll_scope, show_placeholder, smooth_wheel,
    text_input,
};
pub use params::{ParamsEvent, PresetParams};

/// The dialog's width.
const WIDTH: f32 = 1056.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 672.0;
/// The widths of the scopes' column and the preset's.
const NAV_WIDTH: f32 = 208.0;
const ASIDE_WIDTH: f32 = 304.0;
/// The search field's key context: Up and Down there move through the list (`keys::bind_overlay_keys` frees them).
pub const SEARCH_CONTEXT: &str = "LibrarySearch";

/// What the list shows while the search is empty.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Recent,
    Favorites,
    /// A library, or one of its categories.
    Library(Uuid, Option<String>),
}

pub struct LibraryDialog {
    store: Entity<Store>,
    place: Place,
    scope: Scope,
    /// Recently used was made the scope (once there are some) or the operator chose one.
    scope_chosen: bool,
    query: Entity<InputState>,
    picked: Option<PresetKey>,
    params: Entity<PresetParams>,
    inserting: bool,
    /// The row under the pointer: its star shows.
    hovered: Option<PresetKey>,
    /// The focus handles of the rows' buttons (star, ×), so one reached with Tab shows.
    row_buttons: HashMap<(Uuid, String), [FocusHandle; 2]>,
    /// The list of presets: one Tab stop.
    list_focus: FocusHandle,
    close: FocusHandle,
    nav: (ScrollHandle, HoverBar),
    list: (ScrollHandle, HoverBar),
    aside: (ScrollHandle, HoverBar),
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for LibraryDialog {}

/// The libraries offered and their entries, as the dialog shows them now.
struct Shown {
    list: Vec<std::sync::Arc<Library>>,
    all: Vec<Entry>,
    recent: Vec<Entry>,
    favorites: Vec<Entry>,
    prefs: Prefs,
}

impl Shown {
    fn of(store: &Store) -> Self {
        let ids = offered_ids(store.library_view.as_ref());
        let list = store.libraries().map(|libraries| loaded(libraries, &ids)).unwrap_or_default();
        let prefs = store.library_view.as_ref().map(|view| view.prefs.clone()).unwrap_or_default();
        Self {
            all: entries_of(&list),
            recent: entries_for(&prefs.recent, &list),
            favorites: entries_for(&prefs.favorites, &list),
            list,
            prefs,
        }
    }

    fn in_scope(&self, scope: &Scope) -> Vec<Entry> {
        match scope {
            Scope::All => self.all.clone(),
            Scope::Recent => self.recent.clone(),
            Scope::Favorites => self.favorites.clone(),
            Scope::Library(id, category) => self
                .all
                .iter()
                .filter(|entry| {
                    entry.library.id == *id
                        && category
                            .as_ref()
                            .is_none_or(|category| entry.preset().category.as_ref() == Some(category))
                })
                .cloned()
                .collect(),
        }
    }

    fn is_favorite(&self, entry: &Entry) -> bool {
        self.prefs.favorites.iter().any(|key| entry.is(key))
    }
}

impl LibraryDialog {
    pub fn new(store: Entity<Store>, place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let params = cx.new(|_| PresetParams::new("library-param"));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.insert(cx),
                _ => {}
            }),
            cx.subscribe(&params, |this, _, event: &ParamsEvent, cx| match event {
                ParamsEvent::Changed => cx.notify(),
                ParamsEvent::Submit => this.insert(cx),
            }),
        ];
        Self {
            store,
            place,
            scope: Scope::All,
            scope_chosen: false,
            query,
            picked: None,
            params,
            inserting: false,
            hovered: None,
            row_buttons: HashMap::new(),
            list_focus: cx.focus_handle().tab_stop(true),
            close: cx.focus_handle(),
            nav: Default::default(),
            list: Default::default(),
            aside: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    fn query_text(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_owned()
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_none_or(|show| show.mode() == Mode::Show)
    }

    /// The presets the list shows: the search's hits, else the scope's.
    fn shown(&self, shown: &Shown, cx: &App) -> Vec<Entry> {
        let query = self.query_text(cx);
        if query.is_empty() { shown.in_scope(&self.scope) } else { search(shown.all.clone(), &query) }
    }

    /// Picks `entry`, its parameters at their defaults.
    fn pick(&mut self, entry: Option<&Entry>, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = entry.map(Entry::key);
        if let Some(entry) = entry {
            let preset = entry.preset().clone();
            let locked = self.locked(cx);
            self.params.update(cx, |params, cx| {
                params.show(&preset, param_values(&preset, &Values::new()), locked, window, cx)
            });
        }
        cx.notify();
    }

    /// The picked preset among `entries`.
    fn picked_in<'a>(&self, entries: &'a [Entry]) -> Option<(usize, &'a Entry)> {
        let picked = self.picked.as_ref()?;
        entries.iter().enumerate().find(|(_, entry)| entry.is(picked))
    }

    fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        self.scope_chosen = true;
        self.query.update(cx, |query, cx| query.set_value("", window, cx));
        cx.notify();
    }

    /// Inserts the picked preset with its parameters at the place; the dialog closes once it is in.
    fn insert(&mut self, cx: &mut Context<Self>) {
        let shown = Shown::of(self.store.read(cx));
        let list = self.shown(&shown, cx);
        let Some((_, entry)) = self.picked_in(&list) else {
            return;
        };
        let values = self.params.read(cx).values().clone();
        if self.inserting || self.locked(cx) || problem_count(entry.preset(), &values) > 0 {
            return;
        }
        self.inserting = true;
        cx.notify();
        let (key, place, this) = (entry.key(), self.place, cx.entity().downgrade());
        self.store.update(cx, |store, cx| {
            commands::add_preset(
                store,
                key,
                values,
                place,
                move |added, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.inserting = false;
                        if added {
                            cx.emit(DismissEvent);
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    fn toggle_favorite(&mut self, key: PresetKey, favorite: bool, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.change_libraries(
                |libraries| {
                    libraries.set_favorite(key, favorite);
                    Ok(())
                },
                cx,
            )
        });
    }

    /// Takes row `at` off the recently used presets; the row now in its place (else the last) is picked.
    fn forget_recent(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut recent = Shown::of(self.store.read(cx)).recent;
        if at >= recent.len() {
            return;
        }
        let key = recent.remove(at).key();
        self.pick(recent.get(at).or(recent.last()), window, cx);
        self.store.update(cx, |store, cx| {
            store.change_libraries(
                |libraries| {
                    libraries.forget_recent(&key);
                    Ok(())
                },
                cx,
            )
        });
        self.to_list(window, cx);
    }

    fn clear_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.change_libraries(
                |libraries| {
                    libraries.clear_recent();
                    Ok(())
                },
                cx,
            )
        });
        self.to_list(window, cx);
    }

    /// The focus goes to the list: the button that had it is gone.
    fn to_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list_focus, cx);
    }

    /// Over the recently used presets: "Clear list" at the right.
    fn recent_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_none().justify_end().px(space(4.0)).pt(space(2.0)).child(
            link("library-clear-recent", t!("recent.clear"), text::XS, true)
                .on_click(cx.listener(|this, _, window, cx| this.clear_recent(window, cx))),
        )
    }

    /// Up and Down move through the list (from the search field, or anywhere in the dialog that leaves them); in the
    /// list, Home and End go to its ends and Enter inserts.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke;
        if keys.modifiers.modified() {
            return;
        }
        let in_list = self.list_focus.is_focused(window);
        if in_list && keys.key == "enter" {
            cx.stop_propagation();
            window.prevent_default();
            self.insert(cx);
            return;
        }
        let shown = Shown::of(self.store.read(cx));
        let list = self.shown(&shown, cx);
        let last = list.len() as isize - 1;
        let at = self.picked_in(&list).map_or(-1, |(at, _)| at as isize);
        let next = match keys.key.as_str() {
            "down" => at + 1,
            "up" => at - 1,
            "home" if in_list => 0,
            "end" if in_list => last,
            _ => return,
        };
        if list.is_empty() {
            return;
        }
        cx.stop_propagation();
        let next = next.clamp(0, last) as usize;
        self.pick(list.get(next), window, cx);
        self.list.0.scroll_to_item(next);
    }

    /// A scope's button: its icon, name and count; on `selected` while it is the scope and nothing is searched for.
    #[allow(clippy::too_many_arguments)]
    fn scope_button(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        scope: Scope,
        label: String,
        glyph: Option<Icon>,
        count: usize,
        indent: bool,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.scope == scope && !searching;
        let muted = rgb(color::MUTED_FOREGROUND);
        button(id, if selected { color::FG } else { color::FG_2 }, Some(color::HOVER))
            .toggled(selected)
            .accessibility_label(label.clone())
            .w_full()
            .h_auto()
            .justify_start()
            .rounded(radius::SM)
            .px(space(2.0))
            .py(space(1.5))
            .when(indent, |this| this.pl(space(7.0)))
            .when(selected, |this| this.bg(rgb(color::SELECTED)))
            .on_click(cx.listener(move |this, _, window, cx| this.set_scope(scope.clone(), window, cx)))
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(space(2.0))
                    .text(if indent { text::XS } else { text::arbitrary(13.0) })
                    .font_weight(FontWeight::NORMAL)
                    .children(
                        glyph.map(|glyph| {
                            div().flex().flex_none().text_color(muted).child(icon(glyph, px(14.0)))
                        }),
                    )
                    .child(div().min_w_0().flex_grow(1.0).text_left().truncate().child(label))
                    .child(
                        div()
                            .flex_none()
                            .font_family(crate::theme::font::MONO)
                            .text(text::arbitrary(11.0))
                            .text_color(muted)
                            .child(count.to_string()),
                    ),
            )
            .into_any_element()
    }

    /// The scopes: all, recent, favorites, then each library with its categories under a line.
    fn nav(&self, shown: &Shown, searching: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut items = vec![
            self.scope_button(
                "library-scope-all",
                Scope::All,
                t!("library.all"),
                Some(Icon::SquaresFour),
                shown.all.len(),
                false,
                searching,
                cx,
            ),
            self.scope_button(
                "library-scope-recent",
                Scope::Recent,
                t!("library.recent"),
                Some(Icon::ClockCounterClockwise),
                shown.recent.len(),
                false,
                searching,
                cx,
            ),
            self.scope_button(
                "library-scope-favorites",
                Scope::Favorites,
                t!("library.favorites"),
                Some(Icon::Star),
                shown.favorites.len(),
                false,
                searching,
                cx,
            ),
        ];
        for (i, library) in shown.list.iter().enumerate() {
            let mut group = vec![self.scope_button(
                ("library-scope", i),
                Scope::Library(library.id, None),
                localized(&library.name),
                Some(Icon::Books),
                library.presets.len(),
                false,
                searching,
                cx,
            )];
            for (j, category) in library.categories.iter().enumerate() {
                let count = library
                    .presets
                    .iter()
                    .filter(|preset| preset.category.as_ref() == Some(&category.id))
                    .count();
                group.push(self.scope_button(
                    ("library-category", i * 1000 + j),
                    Scope::Library(library.id, Some(category.id.clone())),
                    localized(&category.name),
                    None,
                    count,
                    true,
                    searching,
                    cx,
                ));
            }
            items.push(
                div()
                    .mt(space(2.0))
                    .pt(space(2.0))
                    .border_t_1()
                    .border_color(rgb(color::LINE))
                    .flex()
                    .flex_col()
                    .gap(space(0.5))
                    .children(group)
                    .into_any_element(),
            );
        }
        let content = div()
            .id("library-scopes")
            .role(Role::Navigation)
            .aria_label(t!("library.scopes"))
            .flex()
            .flex_col()
            .gap(space(0.5))
            .p(space(2.0))
            .children(items);
        area(
            "library-nav",
            &self.nav.0,
            &self.nav.1,
            |this: &mut Self| &mut this.nav.1,
            div().id("library-nav-scroll").child(content),
            cx,
        )
    }

    /// A preset of the list: its type's icon, title and where it is from, × among the recently used (`recent`), the
    /// star.
    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        at: usize,
        entry: &Entry,
        shown: &Shown,
        plain: bool,
        recent: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = entry.key();
        let picked = self.picked.as_ref() == Some(&key);
        let favorite = shown.is_favorite(entry);
        let [star_focus, remove_focus] = self
            .row_buttons
            .entry((key.library, key.preset.clone()))
            .or_insert_with(|| [(); 2].map(|()| cx.focus_handle().tab_stop(true)))
            .clone();
        let hovered = self.hovered.as_ref() == Some(&key);
        let reached = |focus: &FocusHandle| focus.is_focused(window) && keyboard_input(cx);
        let star_shown = favorite || hovered || reached(&star_focus);
        let remove_shown = hovered || reached(&remove_focus);
        let star_label = if favorite { t!("library.unfavorite") } else { t!("library.favorite") };
        let origin =
            [if plain { String::new() } else { localized(&entry.library.name) }, entry.category_name()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
        let muted = rgb(color::MUTED_FOREGROUND);
        // Only the picked row's star is a Tab stop: it follows the list.
        let star = ghost(("library-star", at), true)
            .track_focus(&star_focus)
            .tab_stop(picked)
            .toggled(favorite)
            .accessibility_label(star_label.clone())
            .flex_none()
            .h_auto()
            .p(space(1.0))
            .rounded(radius::SM)
            .on_click({
                let key = key.clone();
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_favorite(key.clone(), !favorite, cx);
                })
            })
            .child(
                div()
                    .flex()
                    .when(!star_shown, |this| this.opacity(0.0))
                    .text_color(if favorite { rgb(color::PRIMARY) } else { muted })
                    .child(icon(if favorite { Icon::StarFill } else { Icon::Star }, px(14.0))),
            )
            .with_tip(Tip::new(star_label));
        let remove = recent.then(|| {
            ghost(("library-forget", at), true)
                .track_focus(&remove_focus)
                .tab_stop(picked)
                .accessibility_label(t!("recent.remove"))
                .flex_none()
                .h_auto()
                .p(space(1.0))
                .rounded(radius::SM)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.forget_recent(at, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .when(!remove_shown, |this| this.opacity(0.0))
                        .text_color(muted)
                        .child(icon(Icon::X, px(14.0))),
                )
                .with_tip(Tip::new(t!("recent.remove")))
        });
        let glyph = type_icon(entry.cue_type()).unwrap_or(Icon::Books);
        let hovered_key = key.clone();
        let ring = picked && self.list_focus.is_focused(window) && keyboard_input(cx);
        div()
            .id(("library-preset", at))
            .relative()
            .flex_none()
            .role(Role::ListBoxOption)
            .aria_selected(picked)
            .aria_label(preset_title(entry.preset(), &Values::new()))
            .flex()
            .items_center()
            .gap(space(2.5))
            .rounded(radius::SM)
            .px(space(2.0))
            .py(space(1.5))
            .map(|this| {
                if picked {
                    this.bg(rgb(color::SELECTED))
                } else {
                    this.hover(|style| style.bg(rgb(color::HOVER)))
                }
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(hovered_key.clone());
                } else if this.hovered.as_ref() == Some(&hovered_key) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click({
                let entry = entry.clone();
                cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.pick(Some(&entry), window, cx);
                    if e.click_count() == 2 {
                        this.insert(cx);
                    }
                })
            })
            .child(div().flex().flex_none().text_color(muted).child(icon(glyph, px(16.0))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_grow(1.0)
                    .child(
                        div().truncate().text(text::arbitrary(13.0)).text_color(rgb(color::FG)).child(
                            preset_title(entry.preset(), &param_values(entry.preset(), &Values::new())),
                        ),
                    )
                    .child(div().truncate().text(text::arbitrary(11.0)).text_color(muted).child(origin)),
            )
            .child(div().flex().flex_none().items_center().children(remove).child(star))
            .children(ring.then(|| focus_outline(radius::SM, -2.0).id("library-preset-ring").test_support()))
            .test_support()
            .into_any_element()
    }

    /// The text of an empty list: why it is empty.
    fn empty_text(&self, shown: &Shown, query: &str) -> String {
        if shown.list.is_empty() {
            t!("library.none_enabled")
        } else if !query.is_empty() {
            t!("library.nothing_found", query = query)
        } else {
            match self.scope {
                Scope::Recent => t!("library.no_recent"),
                Scope::Favorites => t!("library.no_favorites"),
                _ => t!("library.empty"),
            }
        }
    }

    /// The picked preset: title, origin, description, parameters, device and "Insert".
    fn aside(&self, picked: Option<&Entry>, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = picked else {
            return empty(t!("library.pick")).id("library-pick").test_support().into_any_element();
        };
        let values = self.params.read(cx).values().clone();
        let preset = entry.preset();
        let locked = self.locked(cx);
        let problems = problem_count(preset, &values);
        let origin = [localized(&entry.library.name), entry.category_name()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let description = localized(&preset.description);
        let device = preset
            .cue
            .get("device")
            .and_then(|device| device.as_str())
            .filter(|_| entry.cue_type() == "osc")
            .and_then(|device| entry.library.device(device));
        let device_note = device.map(|device| {
            let in_show = self.store.read(cx).show.as_ref().is_some_and(|show| {
                show.view.show.devices.iter().any(|shown| {
                    shown.template.as_ref().is_some_and(|template| {
                        template.library == entry.library.id && template.device == device.id
                    })
                })
            });
            let name = localized(&device.name);
            if in_show {
                t!("library.device_used", name = name)
            } else {
                t!("library.device_added", name = name, port = device.port)
            }
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(4.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(
                        div()
                            .id("library-picked-title")
                            .role(Role::Heading)
                            .text(text::SM)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(preset_title(preset, &values))
                            .test_support(),
                    )
                    .child(hint(origin)),
            )
            .when(!description.is_empty(), |this| {
                this.child(
                    div()
                        .text(text::arbitrary(13.0))
                        .line_height(px(19.5))
                        .text_color(rgb(color::FG_2))
                        .child(description),
                )
            })
            .child(self.params.clone())
            .children(device_note.map(hint));
        let tip = if locked {
            Some(t!("library.show_mode"))
        } else if problems > 0 {
            Some(t!("library.fix_params"))
        } else {
            None
        };
        let insert = primary("library-insert")
            .min_h(space(8.0))
            .px(space(3.0))
            .accessibility_label(t!("library.insert"))
            .disabled(problems > 0 || locked || self.inserting)
            .on_click(cx.listener(|_, _, window, cx| {
                // With a number still being typed.
                after_typing(window, cx, |this, _, cx| this.insert(cx));
            }))
            .child(outline_content().child(t!("library.insert")));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(div().flex().flex_col().flex_1().min_h_0().child(area(
                "library-aside",
                &self.aside.0,
                &self.aside.1,
                |this: &mut Self| &mut this.aside.1,
                div().id("library-aside-scroll").child(content),
                cx,
            )))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(space(2.0))
                    .border_t_1()
                    .border_color(rgb(color::LINE))
                    .p(space(3.0))
                    // The tooltip explains the disabled button, so it sits on a wrapper.
                    .child(
                        div()
                            .id("library-insert-wrap")
                            .flex()
                            .when_some(tip, |this, tip| this.with_tip(Tip::new(tip)))
                            .child(insert),
                    ),
            )
            .into_any_element()
    }
}

/// The icon of a cue type, as written in a show file.
pub(crate) fn type_icon(kind: &str) -> Option<Icon> {
    Some(match kind {
        "sound" => Icon::Waveform,
        "playlist" => Icon::Playlist,
        "start_stop" => Icon::Power,
        "pause" => Icon::Pause,
        "volume" => Icon::SpeakerHigh,
        "pan" => Icon::ArrowsLeftRight,
        "rate" => Icon::Gauge,
        "position" => Icon::SkipForward,
        "exit_loop" => Icon::SignOut,
        "reset" => Icon::ArrowCounterClockwise,
        "stopwatch" => Icon::Timer,
        "wait" => Icon::Hourglass,
        "group" => Icon::Stack,
        "goto" => Icon::ArrowElbowDownRight,
        "osc" => Icon::Broadcast,
        "midi" => Icon::PianoKeysBold,
        "scene" => Icon::FilmSlate,
        _ => return None,
    })
}

/// What an empty list says: 13 px in `muted_foreground`, `space(4)` around it.
fn empty(text_: String) -> Div {
    div().p(space(4.0)).text(text::arbitrary(13.0)).text_color(rgb(color::MUTED_FOREGROUND)).child(text_)
}

/// A scrolling column with the hover scrollbar. `scroller` is what scrolls: its children are the ones
/// [`ScrollHandle::scroll_to_item`] reaches.
fn area<V: 'static>(
    id: &'static str,
    scroll: &ScrollHandle,
    shown: &HoverBar,
    bar: fn(&mut V) -> &mut HoverBar,
    scroller: impl StatefulInteractiveElement + Styled + IntoElement,
    cx: &mut Context<V>,
) -> AnyElement {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(smooth_wheel((id, 0usize), scroll))
        .child(scroll_scope(
            scroll,
            scroller
                .flex()
                .flex_col()
                .size_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(scroll),
        ))
        .children(shown.scrollbar(scroll, Instant::now()))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| bar(this).hover(*hovered, cx)))
        .capture_any_mouse_down(cx.listener(move |this, _, _, cx| bar(this).press(true, cx)))
        .capture_any_mouse_up(cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
        .into_any_element()
}

impl DialogView for LibraryDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("library.title").into()
    }

    /// The search field.
    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for LibraryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = Shown::of(self.store.read(cx));
        // Recently used first, once there are some.
        if !self.scope_chosen && !shown.recent.is_empty() {
            self.scope_chosen = true;
            self.scope = Scope::Recent;
        }
        let query = self.query_text(cx);
        let searching = !query.is_empty();
        let list = self.shown(&shown, cx);
        // The first shown entry is picked when the picked one is not shown (any more).
        if self.picked_in(&list).is_none() && (self.picked.is_some() || !list.is_empty()) {
            self.pick(list.first(), window, cx);
        }
        let locked = self.locked(cx);
        self.params.update(cx, |params, cx| params.set_disabled(locked, cx));

        let plain = matches!(self.scope, Scope::Library(..)) && !searching;
        let recent = self.scope == Scope::Recent && !searching;
        let rows: Vec<AnyElement> = if list.is_empty() {
            vec![empty(self.empty_text(&shown, &query)).id("library-empty").test_support().into_any_element()]
        } else {
            list.iter()
                .enumerate()
                .map(|(at, entry)| self.row(at, entry, &shown, plain, recent, window, cx))
                .collect()
        };
        show_placeholder(&self.query, t!("library.search"), window, cx);
        let search_field = div()
            .relative()
            .flex_none()
            .border_b_1()
            .border_color(rgb(color::LINE))
            .p(space(2.0))
            .key_context(SEARCH_CONTEXT)
            .child(
                text_input(&self.query, false)
                    .pl(space(7.0))
                    .aria_label(SharedString::from(t!("library.search"))),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(space(4.5))
                    .flex()
                    .items_center()
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(icon(Icon::MagnifyingGlass, px(14.0))),
            );
        let presets = div()
            .id("library-presets")
            .role(Role::ListBox)
            .aria_label(t!("library.presets"))
            .test_support()
            .track_focus(&self.list_focus)
            .p(space(1.0))
            .children(rows);
        let middle = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(search_field)
            .children((recent && !list.is_empty()).then(|| self.recent_bar(cx)))
            .child(div().flex().flex_col().flex_1().min_h_0().child(area(
                "library-list",
                &self.list.0,
                &self.list.1,
                |this: &mut Self| &mut this.list.1,
                presets,
                cx,
            )));
        let picked = self.picked_in(&list).map(|(_, entry)| entry.clone());
        let nav = self.nav(&shown, searching, cx);
        let aside = self.aside(picked.as_ref(), cx);
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        dialog_box("library-dialog", px(WIDTH), window)
            .h(height)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                dialog_header(t!("library.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(NAV_WIDTH))
                            .flex_none()
                            .min_h_0()
                            .border_r_1()
                            .border_color(rgb(color::LINE))
                            .child(nav),
                    )
                    .child(middle)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(ASIDE_WIDTH))
                            .flex_none()
                            .min_h_0()
                            .border_l_1()
                            .border_color(rgb(color::LINE))
                            .child(aside),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_backend::library::Libraries;
    use jq_backend::session::EditOp;
    use jq_show::Show;

    use super::*;
    use crate::model::{ShowModel, View};

    fn dialog(cx: &mut TestAppContext, show_mode: bool) -> (WindowHandle<LibraryDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View { show: Show::default(), ..View::default() };
        view.settings.show_mode = show_mode;
        let libraries = Arc::new(Libraries::load(None, None, None));
        let store =
            cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))).with_libraries(libraries));
        let place = Place { index: Some(0), group: None };
        let window = cx.add_window(move |window, cx| LibraryDialog::new(store, place, window, cx));
        (window, rx)
    }

    fn picked(window: WindowHandle<LibraryDialog>, cx: &mut TestAppContext) -> Option<String> {
        window.update(cx, |dialog, _, _| dialog.picked.as_ref().map(|key| key.preset.clone())).unwrap()
    }

    /// Every bundled preset is listed (nothing used recently: all of them), the first picked with its title on the
    /// right; Insert adds it at the place with its parameters.
    #[gpui_kit::test]
    fn lists_picks_and_inserts(cx: &mut TestAppContext) {
        let (window, requests) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("library-preset", 1usize)).is_some());
            assert!(window.try_find("library-empty").is_none());
            assert!(window.try_find("library-picked-title").is_some());
            assert_ne!(window.find("library-insert").disabled(), Some(true));
            window.click("library-insert", cx);
        })
        .unwrap();
        let first = picked(window, cx).expect("the first preset is picked");
        let ops: Vec<EditOp> = requests
            .try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect();
        assert!(
            matches!(&ops[..], [EditOp::AddPreset { preset, index: Some(0), group: None, params, .. }]
                if *preset == first && !params.is_empty()),
            "{ops:?}"
        );
        cx.run_until_parked();
    }

    /// Down moves the pick through the list; a search narrows it, and one without hits says so.
    #[gpui_kit::test]
    fn moves_and_searches(cx: &mut TestAppContext) {
        let (window, _) = dialog(cx, false);
        let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        let first = picked(window, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.focus(&close, cx);
            window.press("down", cx);
            window.render_frame(cx);
        })
        .unwrap();
        let second = picked(window, cx);
        assert!(second.is_some() && second != first, "{first:?} then {second:?}");
        window
            .update(cx, |dialog, window, cx| {
                dialog.query.update(cx, |query, cx| query.set_value("zzzz-nothing", window, cx))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("library-empty").is_some());
            assert!(window.try_find("library-pick").is_some(), "nothing picked");
        })
        .unwrap();
    }

    /// Tab goes from the search field to the list (one stop, whatever its length), then to the picked row's star
    /// only; in the list Up, Down, End move the pick, with the ring on the picked row, and Enter inserts.
    #[gpui_kit::test]
    fn the_list_is_one_tab_stop(cx: &mut TestAppContext) {
        let (window, requests) = dialog(cx, false);
        let (search, list) = window
            .update(cx, |dialog, _, cx| (dialog.query.read(cx).focus_handle(cx), dialog.list_focus.clone()))
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.focus(&search, cx);
            window.render_frame(cx);
            window.focus_next(cx);
            window.render_frame(cx);
            assert!(list.is_focused(window), "the list follows the search field");
            window.focus_next(cx);
            window.render_frame(cx);
            assert_eq!(window.find(("library-star", 0usize)).focused(), Some(true), "the picked row's star");
            window.focus_next(cx);
            window.render_frame(cx);
            assert_ne!(window.find(("library-star", 1usize)).focused(), Some(true), "no other row's star");
            window.focus(&list, cx);
            window.press("down", cx);
            window.render_frame(cx);
        })
        .unwrap();
        let second = picked(window, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.press("end", cx);
            window.render_frame(cx);
        })
        .unwrap();
        let last = picked(window, cx);
        assert_ne!(second, last, "End goes to the last preset");
        cx.update_window(window.into(), |_, window, cx| {
            window.press("enter", cx);
        })
        .unwrap();
        assert!(requests.try_iter().any(|request| matches!(request, Request::Edit(..))), "Enter inserts");
        cx.run_until_parked();
    }

    /// Show mode: nothing can be inserted.
    #[gpui_kit::test]
    fn show_mode_locks_inserting(cx: &mut TestAppContext) {
        let (window, requests) = dialog(cx, true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("library-insert").disabled(), Some(true));
        })
        .unwrap();
        window.update(cx, |dialog, _, cx| dialog.insert(cx)).unwrap();
        assert!(requests.try_iter().next().is_none());
    }

    /// The star marks a favorite, which the favorites scope then lists.
    #[gpui_kit::test]
    fn marks_a_favorite(cx: &mut TestAppContext) {
        let (window, _) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("library-star", 0usize), cx);
            window.click("library-scope-favorites", cx);
            window.render_frame(cx);
            assert!(window.try_find(("library-preset", 0usize)).is_some());
            assert!(window.try_find(("library-preset", 1usize)).is_none());
        })
        .unwrap();
    }

    /// The recently used presets: × takes one off the list and picks the next, "Clear list" empties it; other scopes
    /// have neither.
    #[gpui_kit::test]
    fn forgets_recently_used_presets(cx: &mut TestAppContext) {
        let (window, _) = dialog(cx, false);
        let used = window
            .update(cx, |dialog, _, cx| {
                let keys: Vec<PresetKey> =
                    Shown::of(dialog.store.read(cx)).all.iter().take(3).map(Entry::key).collect();
                dialog.store.update(cx, |store, cx| {
                    store.change_libraries(
                        |libraries| {
                            keys.iter().rev().for_each(|key| libraries.used(key.clone()));
                            Ok(())
                        },
                        cx,
                    )
                });
                keys
            })
            .unwrap();
        let recent = |cx: &mut TestAppContext| {
            window.update(cx, |dialog, _, cx| Shown::of(dialog.store.read(cx)).prefs.recent).unwrap()
        };
        assert_eq!(recent(cx), used);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("library-forget", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(recent(cx), [used[0].clone(), used[2].clone()]);
        assert_eq!(picked(window, cx), Some(used[2].preset.clone()));
        cx.update_window(window.into(), |_, window, cx| {
            window.click("library-scope-all", cx);
            window.render_frame(cx);
            assert!(window.try_find(("library-forget", 0usize)).is_none());
            assert!(window.try_find("library-clear-recent").is_none());
            window.click("library-scope-recent", cx);
            window.render_frame(cx);
            window.click("library-clear-recent", cx);
            window.render_frame(cx);
            assert!(window.try_find("library-empty").is_some());
            assert!(window.try_find("library-clear-recent").is_none());
        })
        .unwrap();
        assert!(recent(cx).is_empty());
    }

    /// The picked row stays in view: End scrolls the list down to it, Home back up.
    #[gpui_kit::test]
    fn the_list_follows_the_picked_row(cx: &mut TestAppContext) {
        let (window, _) = dialog(cx, false);
        let list = window.update(cx, |dialog, _, _| dialog.list_focus.clone()).unwrap();
        let press = |key: &str, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.focus(&list, cx);
                window.press(key, cx);
                window.render_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
            window.update(cx, |dialog, _, _| dialog.list.0.offset().y).unwrap()
        };
        assert!(press("end", cx) < px(0.0));
        assert!(press("home", cx) > px(-10.0));
    }

    /// A parameter's number still being typed is inserted, not the one before.
    #[gpui_kit::test]
    fn inserts_the_number_being_typed(cx: &mut TestAppContext) {
        use jq_library::ParamKind;
        let (window, requests) = dialog(cx, false);
        let (label, id, typed) = window
            .update(cx, |dialog, window, cx| {
                let shown = Shown::of(dialog.store.read(cx));
                let found = shown.all.iter().find_map(|entry| {
                    let params = &entry.preset().params;
                    params.iter().find_map(|param| match param.kind {
                        ParamKind::Int { max, default, .. } if max != default => Some((entry, param, max)),
                        _ => None,
                    })
                });
                let (entry, param, max) = found.expect("a preset with a whole number");
                dialog.pick(Some(entry), window, cx);
                (localized(&param.label), param.id.clone(), max)
            })
            .unwrap();
        crate::dialogs::test_support::type_into_field(window, &label, &typed.to_string(), cx);
        cx.update_window(window.into(), |_, window, cx| window.click("library-insert", cx)).unwrap();
        let inserted = requests.try_iter().find_map(|request| match request {
            Request::Edit(op, _) => match *op {
                EditOp::AddPreset { params, .. } => params.get(&id).cloned(),
                _ => None,
            },
            _ => None,
        });
        cx.run_until_parked();
        assert_eq!(inserted, Some(jq_show::ParamValue::Number(typed as f64)));
    }
}
