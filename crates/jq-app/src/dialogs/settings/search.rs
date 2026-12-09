//! The tabs of the settings dialog and the search over them (`lib/settings.ts`'s `SETTINGS_GROUPS`,
//! `lib/settingsView.svelte.ts`, `SettingsPanel.svelte`, `SettingGroup.svelte`, `SettingRow.svelte`).
//!
//! Every tab is a function that adds its groups and rows to a [`Panel`]. A row is found by its tab's title, its
//! group's title, its label and its keywords; the panel counts the rows the search finds and builds a row's control
//! only where it is shown (the open tab, or while searching a row the search finds), so all tabs can be asked for
//! their hits each frame.

use gpui_kit::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, Bounds, FocusHandle, FontWeight, Pixels, Role, SharedString, TestSupportExt, canvas, div, px,
    rgb,
};

use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{Tip, TipExt, hint};

/// A tab of the settings dialog (`SettingsTab`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    Device,
    Routing,
    Show,
    Keys,
    Midi,
    Osc,
    Remote,
    Library,
    Ui,
    Media,
}

/// The tabs in the dialog's order, under the key of their group's heading.
pub const GROUPS: [(&str, &[SettingsTab]); 4] = [
    ("settings.group.audio", &[SettingsTab::Device, SettingsTab::Routing]),
    ("settings.group.show", &[SettingsTab::Show, SettingsTab::Keys]),
    (
        "settings.group.remote",
        &[SettingsTab::Midi, SettingsTab::Osc, SettingsTab::Remote, SettingsTab::Library],
    ),
    ("settings.group.program", &[SettingsTab::Ui, SettingsTab::Media]),
];

impl SettingsTab {
    /// Every tab in the dialog's order.
    pub fn all() -> impl Iterator<Item = SettingsTab> {
        GROUPS.into_iter().flat_map(|(_, tabs)| tabs.iter().copied())
    }

    /// Its name in the web UI (`settings-tab-device`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Routing => "routing",
            Self::Show => "show",
            Self::Keys => "keys",
            Self::Midi => "midi",
            Self::Osc => "osc",
            Self::Remote => "remote",
            Self::Library => "library",
            Self::Ui => "ui",
            Self::Media => "media",
        }
    }

    /// `tabTitle`.
    pub fn title(self) -> String {
        crate::i18n::translate(&format!("settings.tab.{}", self.key()), &[])
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Device => Icon::SpeakerHifi,
            Self::Routing => Icon::ArrowsSplit,
            Self::Show => Icon::Play,
            Self::Keys => Icon::Keyboard,
            Self::Midi => Icon::PianoKeys,
            Self::Osc => Icon::BroadcastRegular,
            Self::Remote => Icon::DeviceTablet,
            Self::Library => Icon::BooksRegular,
            Self::Ui => Icon::CursorClickRegular,
            Self::Media => Icon::WaveformRegular,
        }
    }

    /// The tab `step` places after (or before) this one, round (the arrow keys).
    pub fn step(self, step: isize) -> SettingsTab {
        let order: Vec<_> = Self::all().collect();
        let at = order.iter().position(|tab| *tab == self).unwrap_or(0) as isize;
        order[(at + step).rem_euclid(order.len() as isize) as usize]
    }
}

/// The search's words (`SettingsView.words`): every one must be in a row's text, case ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    words: Vec<String>,
}

impl Search {
    pub fn new(query: &str) -> Self {
        Self { words: query.split_whitespace().map(str::to_lowercase).collect() }
    }

    /// Whether a search runs (`searching`).
    pub fn active(&self) -> bool {
        !self.words.is_empty()
    }

    pub fn matches(&self, text_: &str) -> bool {
        let text_ = text_.to_lowercase();
        self.words.iter().all(|word| text_.contains(word.as_str()))
    }
}

/// A row's mark for settings that behave unlike the rest (`SettingsBadge`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    /// Saved with the show.
    Show,
    /// Applied at once, not with "Apply".
    Now,
    /// A library that comes with the program (outline, without a tooltip).
    Bundled,
    /// One of the operator's own libraries (outline, without a tooltip).
    Own,
}

/// The row the search's Enter opened (`openFirstHit`): it is the area of `focus` (not a Tab stop itself, so the next
/// one is its first control) and tells where it was drawn.
#[derive(Clone)]
pub struct Reveal {
    pub focus: FocusHandle,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// A shown row: a setting with its label, badge and control, or a row that draws itself (a line of a table).
enum Row {
    /// `key` tells rows with the same label apart (two libraries named alike): the element id.
    Setting {
        label: SharedString,
        key: SharedString,
        badge: Option<Badge>,
        content: AnyElement,
    },
    Plain(AnyElement),
    /// A row to be revealed ([`Panel::reveal`]).
    Marked(Box<Row>, Reveal),
}

/// A group of rows with its title (`SettingGroup`), the title's badge, what it acts on (`scope`) and what sits at
/// the title row's right (`aside`: a note or fields of the whole group).
struct Group {
    title: Option<String>,
    badge: Option<Badge>,
    scope: Option<String>,
    aside: Option<AnyElement>,
    rows: Vec<Row>,
    /// What the group says when it has no rows (shown only while not searching).
    empty: Option<String>,
}

/// What a tab adds its groups and rows to (`SettingsPanel`); see the module documentation.
pub struct Panel<'a> {
    tab: SettingsTab,
    search: &'a Search,
    /// This tab is the open one.
    open: bool,
    description: Option<String>,
    note: Option<AnyElement>,
    /// The status and other pieces above the settings.
    above: Vec<AnyElement>,
    /// The groups are a table (see [`Panel::table`]): its head, and what it says when no row is shown.
    table: Option<(Option<AnyElement>, Option<String>)>,
    table_measure: Option<AnyElement>,
    /// Below the settings.
    below: Vec<AnyElement>,
    groups: Vec<Group>,
    hits: usize,
    /// The first row the search finds, by its place among the tab's rows.
    first_hit: Option<usize>,
    /// How many rows the tab added so far, shown or not.
    rows: usize,
    /// The row to mark for revealing it, by its place.
    reveal: Option<(usize, Reveal)>,
    /// How many setting rows of each label were built, so a repeated label gets an id of its own.
    labels: std::collections::HashMap<SharedString, usize>,
}

impl<'a> Panel<'a> {
    pub fn new(tab: SettingsTab, open: bool, search: &'a Search) -> Self {
        Self {
            tab,
            search,
            open,
            description: None,
            note: None,
            above: Vec::new(),
            table: None,
            table_measure: None,
            below: Vec::new(),
            groups: Vec::new(),
            hits: 0,
            first_hit: None,
            rows: 0,
            reveal: None,
            labels: std::collections::HashMap::new(),
        }
    }

    /// Whether the panel is drawn (`showsPanel`): the open tab, or while searching a tab with hits.
    pub fn shown(&self) -> bool {
        if self.search.active() { self.hits > 0 } else { self.open }
    }

    /// Whether the rows' controls are built now: the open tab, or any while searching (only those found are).
    fn builds(&self) -> bool {
        self.open || self.search.active()
    }

    /// Whether a search runs.
    pub fn searching(&self) -> bool {
        self.search.active()
    }

    pub fn tab(&self) -> SettingsTab {
        self.tab
    }

    pub fn hits(&self) -> usize {
        self.hits
    }

    /// The place among the tab's rows of the first one the search finds.
    pub fn first_hit(&self) -> Option<usize> {
        self.first_hit
    }

    /// Marks the row at place `at` (as [`Panel::first_hit`] counts) with `reveal`.
    pub fn reveal(&mut self, at: usize, reveal: Reveal) {
        self.reveal = Some((at, reveal));
    }

    /// The text below the title, left out while searching.
    pub fn description(&mut self, text_: String) {
        self.description = Some(text_);
    }

    /// The state of what the tab sets up (`StatusBar`), above its settings; left out while searching.
    pub fn status(&mut self, build: impl FnOnce() -> AnyElement) {
        self.above(build);
    }

    /// Something above the settings (after the status), left out while searching.
    pub fn above(&mut self, build: impl FnOnce() -> AnyElement) {
        if self.open && !self.search.active() {
            self.above.push(build());
        }
    }

    /// Something below the settings, left out while searching.
    pub fn below(&mut self, build: impl FnOnce() -> AnyElement) {
        if self.open && !self.search.active() {
            self.below.push(build());
        }
    }

    /// The groups are one table (`flex flex-col gap-4`) under `head`, which is left out while searching. `measure`
    /// goes over the whole table (`absolute inset-0`), with its head, to find where it is.
    pub fn table(&mut self, head: impl FnOnce() -> AnyElement, measure: impl FnOnce() -> AnyElement) {
        let shows = self.open && !self.search.active();
        let head = shows.then(head);
        self.table = Some((head, None));
        self.table_measure = shows.then(measure);
    }

    /// What the table says when it shows no row (not while searching).
    pub fn table_empty(&mut self, text_: String) {
        if self.open
            && !self.search.active()
            && let Some((_, empty)) = self.table.as_mut()
        {
            *empty = Some(text_);
        }
    }

    /// A note under the title (`-mt-3`, closer to it than the rest), left out while searching.
    pub fn note(&mut self, build: impl FnOnce() -> AnyElement) {
        if self.open && !self.search.active() {
            self.note = Some(build());
        }
    }

    /// Starts a group; `title` is found by the search with each of its rows.
    pub fn group(&mut self, title: Option<String>) {
        self.group_with(title, None, None);
    }

    /// A [`Panel::group`] with a badge after its title and a note at the title row's right.
    pub fn group_with(&mut self, title: Option<String>, badge: Option<Badge>, aside: Option<String>) {
        let aside = aside.map(IntoElement::into_any_element);
        self.groups.push(Group { title, badge, scope: None, aside, rows: Vec::new(), empty: None });
    }

    /// A [`Panel::group`] with what its settings act on after the title (`font-normal text-muted-foreground`) and
    /// fields at the title row's right, built only where the panel builds its rows.
    pub fn group_of(
        &mut self,
        title: String,
        scope: Option<String>,
        aside: impl FnOnce() -> Option<AnyElement>,
    ) {
        let aside = if self.builds() { aside() } else { None };
        self.groups.push(Group {
            title: Some(title),
            badge: None,
            scope,
            aside,
            rows: Vec::new(),
            empty: None,
        });
    }

    /// What the current group says while it has no rows (`{:else}` of its list); not shown while searching.
    pub fn empty(&mut self, text_: String) {
        if self.open
            && !self.search.active()
            && let Some(group) = self.groups.last_mut()
        {
            group.empty = Some(text_);
        }
    }

    /// A setting (`SettingRow`): `label`, the words `keywords` the search finds besides it, and its control.
    pub fn row(&mut self, label: String, keywords: String, build: impl FnOnce() -> AnyElement) {
        self.row_with(label, keywords, None, build);
    }

    /// A [`Panel::row`] with a badge after its label.
    pub fn row_with(
        &mut self,
        label: String,
        keywords: String,
        badge: Option<Badge>,
        build: impl FnOnce() -> AnyElement,
    ) {
        let label_: SharedString = label.clone().into();
        let mut labels = std::mem::take(&mut self.labels);
        self.add(label, keywords, || {
            let seen = labels.entry(label_.clone()).or_default();
            *seen += 1;
            let key = if *seen == 1 { label_.clone() } else { format!("{label_}-{seen}").into() };
            Row::Setting { label: label_, key, badge, content: build() }
        });
        self.labels = labels;
    }

    /// A row that draws itself (a line of a [`Panel::table`]), found by `label` and `keywords` as a setting is.
    pub fn plain_row(&mut self, label: String, keywords: String, build: impl FnOnce() -> AnyElement) {
        self.add(label, keywords, || Row::Plain(build()));
    }

    fn add(&mut self, label: String, keywords: String, build: impl FnOnce() -> Row) {
        if self.groups.is_empty() {
            self.group(None);
        }
        let group = self.groups.last().and_then(|group| group.title.clone()).unwrap_or_default();
        let found = !self.search.active()
            || self.search.matches(&[self.tab.title(), group, label.clone(), keywords].join(" "));
        let at = self.rows;
        self.rows += 1;
        if self.search.active() && found {
            self.hits += 1;
            self.first_hit.get_or_insert(at);
        }
        if !found || !self.builds() {
            return;
        }
        let row = match &self.reveal {
            Some((marked, reveal)) if *marked == at => Row::Marked(Box::new(build()), reveal.clone()),
            _ => build(),
        };
        if let Some(group) = self.groups.last_mut() {
            group.rows.push(row);
        }
    }

    /// The panel (`flex flex-col gap-5 px-5.5`, `pt-4 pb-2` while searching, else `pt-4.5 pb-7`): the title
    /// (`text-base font-semibold`, while searching `text-[13px] text-muted-foreground`), the description, the status
    /// and the groups with rows to show.
    pub fn render(self) -> impl IntoElement + use<> {
        let searching = self.search.active();
        let title = div()
            .font_weight(FontWeight::SEMIBOLD)
            .map(|this| {
                if searching {
                    this.text(text::arbitrary(13.0)).text_color(rgb(color::MUTED_FOREGROUND))
                } else {
                    this.text(text::BASE)
                }
            })
            .child(self.tab.title());
        let header = div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(title)
            .children(self.description.filter(|_| !searching).map(hint));
        let groups: Vec<_> = self
            .groups
            .into_iter()
            .filter(|group| !group.rows.is_empty() || group.empty.is_some())
            .map(|shown| group(shown).into_any_element())
            .collect();
        let groups: Vec<AnyElement> = match self.table {
            Some((head, empty)) => {
                let empty = empty.filter(|_| groups.is_empty()).map(|empty| {
                    div()
                        .py(space(4.0))
                        .text_center()
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(empty)
                });
                let measure = self.table_measure.map(|measure| div().absolute().inset_0().child(measure));
                vec![
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(space(4.0))
                        .children(measure)
                        .children(head)
                        .children(groups)
                        .children(empty)
                        .into_any_element(),
                ]
            }
            None => groups,
        };
        div()
            .id(gpui_kit::ElementId::Name(format!("settings-panel-{}", self.tab.key()).into()))
            .role(Role::TabPanel)
            .aria_label(SharedString::from(self.tab.title()))
            .flex()
            .flex_col()
            .gap(space(5.0))
            .px(space(5.5))
            .map(|this| {
                if searching {
                    this.pt(space(4.0)).pb(space(2.0))
                } else {
                    this.pt(space(4.5)).pb(space(7.0))
                }
            })
            .child(header)
            .children(self.note.map(|note| div().mt(-space(3.0)).child(note)))
            .children(self.above)
            .children(groups)
            .children(self.below)
            .test_support()
    }
}

/// A group: its title row (`flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-line pb-1.5 text-xs
/// font-semibold text-fg-2`) with the badge and the note (`ml-auto flex flex-wrap items-center gap-3 font-normal
/// text-muted-foreground`), and its rows, or what it says without them (`py-2.5 text-xs text-muted-foreground`).
fn group(group: Group) -> impl IntoElement {
    let count = group.rows.len();
    let (badge_, scope, aside) = (group.badge, group.scope, group.aside);
    let title = group.title.map(|title| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(space(2.0))
            .gap_y(space(1.0))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .pb(space(1.5))
            .text(text::XS)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(color::FG_2))
            .child(title)
            .children(badge_.map(badge))
            .children(scope.map(|scope| {
                div().font_weight(FontWeight::NORMAL).text_color(rgb(color::MUTED_FOREGROUND)).child(scope)
            }))
            .children(aside.map(|aside| {
                div()
                    .ml_auto()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space(3.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(aside)
            }))
    });
    let empty = group.empty.filter(|_| count == 0).map(|empty| hint(empty).py(space(2.5)));
    div()
        .flex()
        .flex_col()
        .children(title)
        .children(group.rows.into_iter().enumerate().map(move |(i, row)| shown_row(row, i + 1 == count)))
        .children(empty)
}

/// A setting (`SettingRow`): `grid grid-cols-[11rem_minmax(0,1fr)] items-start gap-4 border-b border-row-line py-2.5
/// last:border-b-0`, the label `flex flex-wrap items-center gap-2 pt-1.5 text-[13px] text-fg-2`, the control
/// `flex min-w-0 flex-col gap-1.5`. Announced as a group named by its label.
/// A row of a group; every row but the last has a `border-b border-row-line` (`last:border-b-0`).
fn shown_row(row: Row, last: bool) -> AnyElement {
    match row {
        Row::Setting { label, key, badge, content } => {
            setting_row(label, key, badge, content, last).into_any_element()
        }
        Row::Plain(content) => div()
            .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
            .child(content)
            .into_any_element(),
        Row::Marked(row, reveal) => {
            let bounds = reveal.bounds;
            div()
                .relative()
                .track_focus(&reveal.focus)
                .child(shown_row(*row, last))
                .child(
                    canvas(move |drawn, _, _| bounds.set(Some(drawn)), |_, _, _, _| {}).absolute().inset_0(),
                )
                .into_any_element()
        }
    }
}

fn setting_row(
    label_: SharedString,
    key: SharedString,
    badge_: Option<Badge>,
    content: AnyElement,
    last: bool,
) -> impl IntoElement {
    let label = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .w(space(44.0))
        .items_center()
        .gap(space(2.0))
        .pt(space(1.5))
        .text(text::arbitrary(13.0))
        .text_color(rgb(color::FG_2))
        // A text box of its own, at most the column's width: a bare text in a flex row keeps to one line in GPUI,
        // where the browser wraps it.
        .child(div().max_w_full().min_w_0().child(label_.clone()))
        .children(badge_.map(badge));
    div()
        .id(gpui_kit::ElementId::Name(format!("setting-{key}").into()))
        .role(Role::Group)
        .aria_label(label_)
        .flex()
        .items_start()
        .gap(space(4.0))
        .py(space(2.5))
        .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
        .child(label)
        .child(div().flex().flex_1().min_w_0().flex_col().gap(space(1.5)).child(content))
        .test_support()
}

/// `SettingsBadge`: an outline badge (`rounded-md border px-1.5 py-px text-[11px] font-semibold uppercase`) in the
/// primary colour (this show) or the fade colour (at once), with its tooltip.
pub fn badge(kind: Badge) -> impl IntoElement {
    let (label, tip, foreground, line, fill) = match kind {
        Badge::Show => (
            t!("settings.badge_show"),
            Some(t!("settings.badge_show_tip")),
            color::PRIMARY,
            alpha(color::PRIMARY, 0.4),
            alpha(color::PRIMARY, 0.1),
        ),
        Badge::Now => (
            t!("settings.badge_now"),
            Some(t!("settings.badge_now_tip")),
            color::FADE_SOFT,
            rgb(color::FADE_LINE).into(),
            alpha(color::FADE, 0.1),
        ),
        // `variant="outline"`: `border-current` in the label's `text-fg-2`.
        Badge::Bundled | Badge::Own => {
            let label =
                if kind == Badge::Bundled { t!("library_tab.bundled") } else { t!("library_tab.own") };
            (label, None, color::FG_2, rgb(color::FG_2).into(), gpui_kit::transparent_black())
        }
    };
    let label = label.to_uppercase();
    div()
        .id(gpui_kit::ElementId::Name(format!("settings-badge-{label}").into()))
        .role(Role::Label)
        .aria_label(SharedString::from(label.clone()))
        .flex_none()
        .px(space(1.5))
        .py(px(1.0))
        .rounded(radius::MD)
        .border_1()
        .border_color(line)
        .bg(fill)
        .text_color(rgb(foreground))
        .text_size(px(11.0))
        .line_height(px(11.0 * 20.0 / 14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when_some(tip, |this, tip| this.with_tip(Tip::new(tip)))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_must_be_found() {
        let search = Search::new("  Buffer  LAT ");
        assert!(search.active());
        assert!(search.matches("Audio device Buffer size latency"));
        assert!(!search.matches("Buffer size"));
        assert!(!Search::new("   ").active());
    }

    #[test]
    fn the_arrows_go_round_all_tabs() {
        assert_eq!(SettingsTab::all().count(), 10);
        assert_eq!(SettingsTab::Device.step(-1), SettingsTab::Media);
        assert_eq!(SettingsTab::Routing.step(1), SettingsTab::Show);
        assert_eq!(SettingsTab::Media.step(1), SettingsTab::Device);
    }

    #[test]
    fn a_panel_counts_and_builds_only_what_it_shows() {
        let search = Search::new("cache");
        let mut panel = Panel::new(SettingsTab::Media, false, &search);
        panel.group(Some(t!("media_tab.changes")));
        let mut built = 0;
        panel.row(t!("media_tab.watch"), t!("media_tab.watch_keywords"), || {
            built += 1;
            div().into_any_element()
        });
        panel.group(Some(t!("media_tab.waveforms")));
        panel.row(t!("media_tab.peak_cache"), "cache".into(), || {
            built += 1;
            div().into_any_element()
        });
        assert_eq!((panel.hits(), built), (1, 1));
        assert!(panel.shown(), "a tab with hits shows while searching");
        assert_eq!(panel.first_hit(), Some(1), "the second row");

        // Not searching: only the open tab builds its rows.
        let search = Search::default();
        let mut panel = Panel::new(SettingsTab::Media, false, &search);
        let mut built = false;
        panel.row(t!("media_tab.watch"), String::new(), || {
            built = true;
            div().into_any_element()
        });
        assert!(!built && !panel.shown());
    }
}
