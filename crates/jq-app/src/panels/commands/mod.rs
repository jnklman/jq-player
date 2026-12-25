//! The command line: a field at the bottom of the panel that takes commands (`cue 1 set volume 5`,
//! [`jq_core::command`]), over it a line that says what Enter would do or what is wrong, and above that what was done,
//! the newest at the bottom. While something is typed the suggestions for the next word stand there instead, before
//! them what a wrong line was probably meant to be.
//!
//! Tab takes the marked suggestion or else the first, Up and Down mark one, and Enter takes a marked one; without one
//! it does what is typed, or puts the first correction of a wrong line into the field, which it never does at once.
//! Tab leaves the field only while it is empty. In the empty field Up and Down bring earlier lines back. A line that
//! is refused stays, the word that is wrong selected. The suggestions are a list of the panel's own, not gpui-component's completion menu:
//! that one takes Enter for its first entry, which would do something else than what is typed.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, Focusable, KeyDownEvent, MouseButton, Role, ScrollHandle, SharedString,
    Subscription, TestSupportExt, Window, div, rgb,
};
use jq_core::command::{
    Completion, Done, Edit, Plan, Problem, Scene, Suggestion, complete, corrections, parse, present,
};
use jq_show::{Cue, CueId};

use super::PanelId;
use super::frame::PanelFrame;
use crate::commands;
use crate::i18n::t;
use crate::layout::Mode;
use crate::model::{RunState, ShowModel};
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, radius, space, text as size};
use crate::widgets::{HoverBar, HoverBarExt, scroll_scope, smooth_wheel, text_input};
use jq_backend::backend::Request;

mod own;
mod text;

pub use text::{Before, Entry, Failure};

/// The key context of the field, by which the window's keys know it.
pub const COMMAND_LINE: &str = "CommandLine";
/// Also that of the field with nothing typed.
pub const BLANK: &str = "CommandLineBlank";
/// Lines kept at most.
const KEPT: usize = 200;

pub struct CommandLine {
    store: Entity<Store>,
    input: Entity<InputState>,
    /// The suggestion marked with the arrows.
    marked: Option<usize>,
    /// Which of the earlier lines is in the field ([`Store::commands`]).
    earlier: Option<usize>,
    /// Why the line in the field was refused, until it changes.
    refused: Option<Failure>,
    /// The line on its way: Enter does not send it twice, but does send another.
    sending: Option<SharedString>,
    /// The log's and the suggestions'.
    scroll: [ScrollHandle; 2],
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

/// What the line in the field comes to.
enum Reading {
    Nothing,
    Does(Box<Plan>, Before),
    Wrong(Problem, Range<usize>),
}

/// What can be taken instead of typing on.
enum Offer {
    /// What a wrong line was probably meant to be.
    Line(String),
    /// The word being typed.
    Word(Suggestion),
}

/// Whether the cue plays, is paused or waits to start, or something inside it.
fn runs(show: &ShowModel, state: &RunState, id: CueId) -> bool {
    let itself = |id: CueId| {
        state.active.iter().any(|active| active.cue == id)
            || state.waiting.iter().any(|waiting| waiting.cue == id)
            || state.gaps.iter().any(|gap| gap.cue == id)
            || state.fading.iter().any(|fading| fading.cue == id)
    };
    itself(id) || show.cue(id).is_some_and(|cue| cue.descendants().into_iter().any(itself))
}

/// How much of `after`, the text behind the cursor, is still of the word whose beginning is `typed`; a quoted one goes up
/// to its closing quote.
fn rest_of_word(typed: &str, after: &str) -> usize {
    if typed.is_empty() {
        return 0;
    }
    // Not closed yet.
    let open = typed.chars().next().filter(|c| matches!(c, '"' | '\'') && typed.matches(*c).count() % 2 == 1);
    let quote = open.and_then(|quote| after.find(quote)).map(|at| at + 1);
    quote.or_else(|| after.find(char::is_whitespace)).unwrap_or(after.len())
}

/// Calls `f` with the open show, what is running and what commands depend on.
fn with_scene<T>(store: &Store, f: impl FnOnce(&ShowModel, &RunState, &Scene) -> T) -> Option<T> {
    let show = store.show.as_ref()?;
    let state = &store.state;
    let selected = store.target_cues();
    let runs = |id: CueId| runs(show, state, id);
    let active =
        || -> Vec<CueId> { show.view.show.roots().map(|cue: &Cue| cue.id).filter(|id| runs(*id)).collect() };
    let curves = store.libraries().map(|libraries| libraries.curves()).unwrap_or_default();
    let chains = store.libraries().map(|libraries| libraries.chains()).unwrap_or_default();
    let scene = Scene {
        show: &show.view.show,
        curves: &curves,
        chains: &chains,
        playhead: state.playhead,
        selected: &selected,
        active: &active,
        runs: &runs,
        // A sound cue's file, or a playlist's items.
        lengths: &|id, index| {
            let info = show.view.cue_info.get(&id)?;
            info.item_durations.get(index).copied().flatten().or(info.file_duration.filter(|_| index == 0))
        },
        edit: show.mode() == Mode::Edit,
        undo: show.view.can_undo,
        redo: show.view.can_redo,
        clipboard: show.view.can_paste,
    };
    Some(f(show, state, &scene))
}

impl CommandLine {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).context_menu(false));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                if *event == StoreEvent::FocusCommands {
                    this.focus(window, cx);
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    (this.marked, this.earlier, this.refused) = (None, None, None);
                    this.scroll[1].set_offset(Default::default());
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            }),
        ];
        let mut this = Self {
            store,
            input,
            marked: None,
            earlier: None,
            refused: None,
            sending: None,
            scroll: Default::default(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        };
        this.scroll[0].scroll_to_bottom();
        this.focus(window, cx);
        this
    }

    /// Takes the focus if it was asked for, the line selected to type over.
    fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.store.update(cx, |store, _| std::mem::take(&mut store.focus_commands)) {
            return;
        }
        if !window.is_window_active() {
            window.activate_window();
        }
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Puts `line` into the field.
    fn set(&mut self, line: String, window: &mut Window, cx: &mut Context<Self>) {
        (self.marked, self.refused) = (None, None);
        self.input.update(cx, |input, cx| input.set_value(line, window, cx));
        cx.notify();
    }

    /// The suggestions at the cursor.
    fn completion(&self, cx: &App) -> Completion {
        let input = self.input.read(cx);
        let line = input.value();
        let before = line.get(..input.cursor()).unwrap_or(&line);
        with_scene(self.store.read(cx), |_, _, scene| complete(before, scene)).unwrap_or_default()
    }

    /// What is offered for the line: corrections of all of it, then the suggestions at the cursor.
    fn offers(&self, completion: &Completion, cx: &App) -> Vec<Offer> {
        let line = self.input.read(cx).value();
        let lines = corrections(&line);
        let before = line.get(..completion.start).unwrap_or_default();
        let words = completion.suggestions.iter().filter(|word| {
            // Not the same once more.
            !lines.contains(&format!("{before}{}", word.insert))
        });
        let words: Vec<Offer> = words.cloned().map(Offer::Word).collect();
        lines.into_iter().map(Offer::Line).chain(words).collect()
    }

    fn read(&self, cx: &App) -> Reading {
        let line = self.input.read(cx).value();
        let command = match parse(&line) {
            None => return Reading::Nothing,
            Some(Err((problem, at))) => return Reading::Wrong(problem, at),
            Some(Ok(command)) => command,
        };
        let plan = with_scene(self.store.read(cx), |show, state, scene| {
            command.check(scene).map(|plan| {
                let before = Before::of(&plan, show, state);
                (plan, before)
            })
        });
        match plan {
            None => Reading::Nothing,
            Some(Ok((plan, before))) => Reading::Does(Box::new(plan), before),
            Some(Err(problem)) => Reading::Wrong(problem, 0..line.len()),
        }
    }

    /// Whether the suggestions are shown: while something is typed, and before there is anything else to show.
    fn suggesting(&self, window: &Window, cx: &App) -> bool {
        let typed = !self.input.read(cx).value().trim().is_empty();
        let focused = self.input.focus_handle(cx).is_focused(window);
        focused && self.earlier.is_none() && (typed || self.store.read(cx).commands.is_empty())
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let correction = corrections(&self.input.read(cx).value()).into_iter().next();
        match (self.marked, correction) {
            (Some(marked), _) => self.take(marked, window, cx),
            (None, Some(line)) => self.replace(line, window, cx),
            (None, None) => self.run(window, cx),
        }
    }

    /// Puts `line` into the field to go on with.
    fn replace(&mut self, line: String, window: &mut Window, cx: &mut Context<Self>) {
        let end = line.len();
        self.earlier = None;
        self.set(line, window, cx);
        self.input.update(cx, |input, cx| input.set_selected_range(end..end, cx));
    }

    /// Takes offer `i`: a line, or a word in the place of all of the one the cursor is in.
    fn take(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let completion = self.completion(cx);
        let suggestion = match self.offers(&completion, cx).into_iter().nth(i) {
            Some(Offer::Line(line)) => return self.replace(line, window, cx),
            Some(Offer::Word(suggestion)) => suggestion,
            None => return,
        };
        let input = self.input.read(cx);
        let (line, cursor) = (input.value(), input.cursor());
        let after = line.get(cursor..).unwrap_or_default();
        let after = &after[rest_of_word(&line[completion.start..cursor], after)..];
        let after = after.trim_start();
        let space = if suggestion.goes_on || !after.is_empty() { " " } else { "" };
        let before = format!("{}{}{space}", &line[..completion.start], suggestion.insert);
        let at = before.len();
        self.earlier = None;
        self.set(format!("{before}{after}"), window, cx);
        self.input.update(cx, |input, cx| input.set_selected_range(at..at, cx));
    }

    /// Does what is typed. The field is emptied once it is done.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.input.read(cx).value();
        let command = match parse(&line) {
            _ if self.sending.as_ref() == Some(&line) => return,
            None => return,
            Some(Err((problem, at))) => return self.refuse(Failure::Problem(problem), at, window, cx),
            Some(Ok(command)) => command,
        };
        let (plan, before) = match self.read(cx) {
            Reading::Does(plan, before) => (Some(*plan), before),
            _ => (None, Before::default()),
        };
        let store = self.store.read(cx);
        let mut select =
            plan.as_ref().and_then(|plan| commands::selection_after(store, plan.edit.as_ref()?, &plan.cues));
        let answer = match plan {
            Some(plan) if matches!(plan.edit, Some(Edit::Help(_))) => {
                self.log(
                    Entry { line: line.trim().to_owned(), done: Done { plan, ..Done::default() }, before },
                    cx,
                );
                self.scroll[0].scroll_to_top_of_item(self.store.read(cx).commands.len() - 1);
                return self.set(String::new(), window, cx);
            }
            Some(plan) if let Some(Edit::Ui(ui)) = plan.edit => {
                let cues = plan.cues.clone();
                let done = Done { plan, ..Done::default() };
                self.log(Entry { line: line.trim().to_owned(), done, before }, cx);
                self.scroll[0].scroll_to_bottom();
                self.set(String::new(), window, cx);
                self.earlier = None;
                // Last: it may take the focus, or hide the panel.
                return own::run(ui, &cues, &self.store, window, cx);
            }
            _ => {
                let cues = store.target_cues();
                store.request(|reply| Request::Command(Box::new(command), cues, reply), cx)
            }
        };
        self.sending = Some(line.clone());
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.sending.as_ref() == Some(&line) {
                    this.sending = None;
                }
                let same = this.input.read(cx).value() == line;
                match answer {
                    Some(Ok(Ok(done))) => {
                        // As after the keys that do the same: the next line is about the copies.
                        if !done.added.is_empty() {
                            let (revision, added) = (done.revision, done.added.clone());
                            let select = move |store: &mut Store, cx: &mut Context<Store>| {
                                commands::select_cues(store, &added, cx);
                            };
                            this.store.update(cx, |store, cx| store.when_shown(revision, select, cx));
                        } else if let Some(select) = select.take() {
                            let shown = |store: &mut Store, cx: &mut Context<Store>| {
                                store.when_shown(done.revision, select, cx);
                            };
                            this.store.update(cx, shown);
                        }
                        this.log(Entry { line: line.trim().to_owned(), done, before }, cx);
                        this.scroll[0].scroll_to_bottom();
                        if same {
                            this.earlier = None;
                            this.set(String::new(), window, cx);
                        }
                    }
                    Some(Ok(Err(problem))) => {
                        this.refused(&line, Failure::Problem(problem), same, window, cx);
                    }
                    Some(Err(error)) => this.refused(&line, Failure::Refused(error), same, window, cx),
                    None => cx.notify(),
                }
            });
        })
        .detach();
    }

    /// Adds what was done to the log.
    fn log(&self, entry: Entry, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            let full = store.commands.len() >= KEPT;
            store.commands.drain(..usize::from(full));
            store.commands.push(entry);
            cx.notify();
        });
    }

    /// Says why `line`, which was sent, did nothing: in the panel if it is still in the field (`same`), else as a
    /// notice.
    fn refused(
        &mut self,
        line: &SharedString,
        why: Failure,
        same: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if same {
            return self.refuse(why, 0..line.len(), window, cx);
        }
        self.store.update(cx, |store, cx| {
            let why = store.show.as_ref().map(|show| text::failure_text(&why, show)).unwrap_or_default();
            store.fail_with("command.failed", vec![("line", line.to_string()), ("why", why)], cx);
        });
    }

    /// Says why the line does nothing and selects the part `at` that is wrong.
    fn refuse(&mut self, why: Failure, at: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.refused = Some(why);
        // Where only a word is missing the cursor stays at the end; a whole line is not typed over.
        let length = self.input.read(cx).value().len();
        let at = if at == (0..length) { length..length } else { at };
        if self.input.focus_handle(cx).is_focused(window) {
            self.input.update(cx, |input, cx| input.set_selected_range(at, cx));
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke;
        if keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform || keys.modifiers.shift {
            return;
        }
        let count = if self.suggesting(window, cx) { self.offers(&self.completion(cx), cx).len() } else { 0 };
        let blank = self.input.read(cx).value().trim().is_empty();
        match keys.key.as_str() {
            "tab" if count > 0 => self.take(self.marked.unwrap_or(0), window, cx),
            "tab" if blank => window.focus_next(cx),
            // It completes: with nothing to complete, typing goes on.
            "tab" => {}
            "up" | "down" => {
                let down = keys.key == "down";
                if self.earlier.is_some() || (blank && self.marked.is_none() && !down) {
                    self.bring_back(!down, window, cx);
                } else if count > 0 {
                    let marked = match (self.marked, down) {
                        (None, true) => 0,
                        (None, false) => count - 1,
                        (Some(at), true) => (at + 1) % count,
                        (Some(at), false) => (at + count - 1) % count,
                    };
                    self.marked = Some(marked);
                    self.scroll[1].scroll_to_item(marked);
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    /// Puts the line before (`older`) or after the one brought back last into the field; after the newest it is empty
    /// again.
    fn bring_back(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let commands = &self.store.read(cx).commands;
        let now = self.earlier.and_then(|at| commands.get(at)).map(|entry| entry.line.clone());
        let other = |at: &usize| commands.get(*at).is_some_and(|entry| Some(&entry.line) != now.as_ref());
        let next = match (self.earlier, older) {
            (Some(at), true) => (0..at).rev().find(other).or(Some(at)),
            (Some(at), false) => (at + 1..commands.len()).find(other),
            (None, true) => commands.len().checked_sub(1),
            (None, false) => None,
        };
        let line = next.and_then(|at| commands.get(at)).map(|entry| entry.line.clone());
        self.earlier = next;
        self.set(line.unwrap_or_default(), window, cx);
    }

    /// The line over the field: what Enter would do, what is wrong, or what can be typed; whether it is an error.
    fn status(&self, completion: &Completion, cx: &App) -> (String, bool) {
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else { return (String::new(), false) };
        if let Some(refused) = &self.refused {
            return (text::failure_text(refused, show), true);
        }
        let line = self.input.read(cx).value();
        // With what is there now in front of what can be typed.
        let expects = |expects| {
            let typed = line.get(..self.input.read(cx).cursor()).unwrap_or(&line);
            let now = with_scene(store, |show, state, scene| {
                present(typed, scene).map(|present| text::present_text(&present, show, state))
            });
            let parts = [now.flatten(), Some(text::expect_text(expects))];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
        };
        match self.read(cx) {
            Reading::Nothing => (String::new(), false),
            Reading::Does(plan, before) => {
                let does = text::plan_text(&plan, &before, show);
                let more = completion.expects.filter(|_| line.ends_with(char::is_whitespace));
                let more = more.map(text::expect_text);
                (more.map_or_else(|| does.clone(), |more| format!("{does} · {more}")), false)
            }
            // A word not typed to its end yet is no mistake while it can still become one that fits.
            Reading::Wrong(Problem::Incomplete { expects: missing }, _) => {
                (expects(completion.expects.unwrap_or(missing)), false)
            }
            Reading::Wrong(Problem::Unknown { .. } | Problem::Value { .. }, at)
                if at.end == line.len() && !completion.suggestions.is_empty() =>
            {
                (completion.expects.map(expects).unwrap_or_default(), false)
            }
            Reading::Wrong(problem, at) => {
                // Said at once, but no mistake either while more of the word may come.
                let goes_on = at.end == line.len() && !completion.suggestions.is_empty();
                (text::failure_text(&Failure::Problem(problem), show), !goes_on)
            }
        }
    }

    /// A suggestion's row: the word, and what it stands for; dimmed if it would be refused (`off`), which `meaning`
    /// says too.
    fn suggestion(
        &self,
        i: usize,
        word: String,
        meaning: String,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let marked = self.marked == Some(i);
        div()
            .id(("command-suggestion", i))
            .role(Role::ListBoxOption)
            .aria_label(format!("{word}, {meaning}"))
            .aria_selected(marked)
            .flex()
            .flex_none()
            .items_center()
            .gap(space(3.0))
            .rounded(radius::MD)
            .px(space(2.0))
            .py(space(1.0))
            .when(marked, |this| this.bg(rgb(color::ACCENT)))
            .hover(|style| style.bg(rgb(color::ACCENT)))
            // The field keeps the focus.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, window, cx| this.take(i, window, cx)))
            .child(div().flex_none().mono().text(size::SM).when(off, |this| this.opacity(0.5)).child(word))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text(size::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(meaning),
            )
            .test_support()
    }

    /// What was done on one line of the log.
    fn entry(i: usize, entry: &Entry, show: &ShowModel) -> impl IntoElement + use<> {
        let help = match &entry.done.plan.edit {
            Some(Edit::Help(word)) => text::help_rows(*word),
            _ => Vec::new(),
        };
        let done = if help.is_empty() {
            text::entry_text(entry, show)
        } else {
            help.iter().map(|(typed, does)| format!("{typed}: {does}")).collect::<Vec<_>>().join("\n")
        };
        let foreground = if entry.done.locked_out { color::STOP_SOFT } else { color::MUTED_FOREGROUND };
        div()
            .id(("command-done", i))
            .role(Role::ListItem)
            .aria_label(format!("{}: {done}", entry.line))
            .flex_none()
            .px(space(2.0))
            .py(space(1.0))
            .child(div().mono().text(size::SM).child(entry.line.clone()))
            .when(help.is_empty(), |this| {
                this.child(div().text(size::XS).text_color(rgb(foreground)).child(done))
            })
            .children(help.into_iter().map(|(typed, does)| {
                let does = div().text_color(rgb(color::MUTED_FOREGROUND)).child(does);
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(space(3.0))
                    .pt(space(1.0))
                    .text(size::XS)
                    .child(div().mono().child(typed))
                    .child(does)
            }))
            .test_support()
    }
}

impl Render for CommandLine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // While the log is shown for an empty field, nothing asks for it.
        let suggesting = self.suggesting(window, cx);
        let blank = self.input.read(cx).value().trim().is_empty();
        let completion = if blank && !suggesting { Completion::default() } else { self.completion(cx) };
        let offers = if suggesting { self.offers(&completion, cx) } else { Vec::new() };
        let suggesting = !offers.is_empty();
        let (status, wrong) = self.status(&completion, cx);
        let store = self.store.read(cx);
        let show = store.show.as_ref();
        let which = usize::from(suggesting);
        let list = div()
            .id(if suggesting { "command-suggestions" } else { "command-log" })
            .flex()
            .flex_col()
            .size_full()
            .p(space(2.0))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll[which]);
        let list = if suggesting {
            let rows: Vec<(String, String, bool)> = (offers.into_iter())
                .filter_map(|offer| {
                    let show = show?;
                    let suggestion = match offer {
                        Offer::Line(line) => return Some((line, t!("command.correction"), false)),
                        Offer::Word(suggestion) => suggestion,
                    };
                    let meaning = text::meaning_text(&suggestion.meaning, show, &store.state);
                    let why = suggestion.off.map(|why| text::failure_text(&Failure::Problem(why), show));
                    let off = why.is_some();
                    let meaning = [Some(meaning), why].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                    Some((suggestion.insert, meaning, off))
                })
                .collect();
            let rows: Vec<_> = (rows.into_iter().enumerate())
                .map(|(i, (word, meaning, off))| {
                    self.suggestion(i, word, meaning, off, cx).into_any_element()
                })
                .collect();
            list.role(Role::ListBox).aria_label(t!("command.suggestions")).children(rows)
        } else {
            let entries: Vec<_> = (store.commands.iter().enumerate())
                .filter_map(|(i, entry)| Some(Self::entry(i, entry, show?).into_any_element()))
                .collect();
            let none = entries.is_empty().then(|| {
                div()
                    .px(space(2.0))
                    .text(size::SM)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("command.none"))
            });
            list.role(Role::List).aria_label(t!("command.log")).children(none).children(entries)
        };
        let scroll = &self.scroll[which];
        let area = div()
            .id("command-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(smooth_wheel("command-wheel", scroll))
            .child(scroll_scope(scroll, list))
            .children(self.bar.scrollbar(scroll, Instant::now()))
            .hover_bar(|this: &mut Self| &mut this.bar, cx);
        let status = div()
            .id("command-status")
            .role(Role::Status)
            .aria_label(status.clone())
            .flex_none()
            .px(space(4.0))
            .pb(space(1.5))
            .min_h(size::XS.line + space(1.5))
            .text(size::XS)
            .text_color(rgb(if wrong { color::STOP_SOFT } else { color::MUTED_FOREGROUND }))
            .child(status)
            .test_support();
        let context = if blank { format!("{COMMAND_LINE} {BLANK}") } else { COMMAND_LINE.to_owned() };
        let field = div()
            .key_context(context.as_str())
            .on_key_down(cx.listener(Self::on_key))
            .flex_none()
            .px(space(2.0))
            .pb(space(2.0))
            .child(text_input(&self.input, false).mono().aria_label(t!("command.title")));
        PanelFrame::new(PanelId::Commands.title())
            .panel(PanelId::Commands)
            .child(area)
            .child(status)
            .child(field)
    }
}

#[cfg(test)]
mod tests;
