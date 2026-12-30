//! What has to be decided about the two computers, one thing at a time in one dialog, the most urgent first ([`Matter`]):
//! the primary has failed, it was started anew, which version of the show counts, where the show's media files are.
//!
//! The dialog opens and goes by itself, with the reason for it. So nothing pressed at that moment may answer it: it takes
//! the focus itself, none of its buttons does, and for [`GUARD`] after it came or its question changed they take no
//! click. Keys do in it what they do elsewhere.
//!
//! On a computer that is in control of the show no question comes up in show mode or while something runs, as a dialog
//! covers the controls; the redundancy popover then has a button for it ([`waiting`]). So it has for a question that was put off. One the
//! operator has opened by that button stays, whatever runs.

use std::time::{Duration, Instant};

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Render, Role,
    SharedString, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::{Answer, Call, FolderQuestion, Question, VersionInfo};

use super::texts::{self, Tone, other};
use crate::dialogs::DialogKind;
use crate::format::{date_time_short, file_size};
use crate::i18n::t;
use crate::pick::{self, Pick};
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Button, DialogHost, DialogView, closer, dialog_box, dialog_footer, dialog_header, filled, outline,
    primary,
};

/// For so long after the dialog came, or asks something else, its buttons take no click: it was meant for what was there
/// before.
pub const GUARD: Duration = Duration::from_millis(500);
const WIDTH: f32 = 520.0;
/// How many cues or messages are named.
const NAMED: usize = 3;

/// Something to decide, the most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Matter {
    /// The primary has failed or seems to have: take over?
    Trouble,
    /// The primary was started anew while cues still run here.
    Restarted,
    /// The two have different versions of the show.
    Version,
    /// Where the show's media files are on this computer.
    Folder,
}

impl Matter {
    /// What there is to decide now.
    fn all(store: &Store) -> Vec<Self> {
        let state = &store.state.redundancy;
        let asks = state.trouble.is_some_and(|trouble| trouble.asks);
        let question = state.question.map(|question| match question {
            Question::PrimaryRestarted => Self::Restarted,
            Question::Version { .. } => Self::Version,
        });
        let folder = state.media.as_ref().is_some_and(|media| media.question.is_some());
        asks.then_some(Self::Trouble)
            .into_iter()
            .chain(question)
            .chain(folder.then_some(Self::Folder))
            .collect()
    }

    /// Whether it comes up by itself.
    fn comes_up(self, store: &Store) -> bool {
        let covers = store.operated() && !(store.editing() && store.state.is_idle());
        self == Self::Trouble || !covers && !store.asking.put_off.contains(&self)
    }

    /// What it is called: by its dialog, and by the button in the redundancy popover that leads there.
    pub fn short(self) -> String {
        match self {
            Self::Trouble => t!("redundancy.matter.trouble"),
            Self::Restarted => t!("redundancy.matter.restarted"),
            Self::Version => t!("redundancy.matter.version"),
            Self::Folder => t!("redundancy.matter.folder"),
        }
    }
}

/// How far the operator is with what there is to decide.
#[derive(Default)]
pub struct Asking {
    /// Asked in the dialog.
    now: Option<Matter>,
    /// Opened by the operator, until the dialog is there.
    opened: Option<Matter>,
    /// Not asked again by itself, for as long as it stays.
    put_off: Vec<Matter>,
}

/// What waits to be decided while the dialog is not open, for the popover's button. Not [`Matter::Trouble`]: its dialog
/// always comes up by itself, and the popover has "Take over" anyway.
pub fn waiting(store: &Store) -> Option<Matter> {
    Matter::all(store)
        .into_iter()
        .find(|matter| *matter != Matter::Trouble)
        .filter(|_| store.asking.now.is_none())
}

/// Opens the dialog for `matter`, in the main window.
pub fn open(store: &mut Store, matter: Matter, cx: &mut Context<Store>) {
    store.asking.put_off.retain(|other| *other != matter);
    store.asking.opened = Some(matter);
    store.open_dialog(DialogKind::Redundancy(matter), cx);
}

/// The state is another one: has the dialog opened on `host` if something is to be decided that comes up by itself.
pub fn ask(store: &Entity<Store>, host: &Entity<DialogHost>, window: &mut Window, cx: &mut App) {
    let now = store.read(cx);
    let all = Matter::all(now);
    if now.asking.put_off.iter().any(|matter| !all.contains(matter)) {
        store.update(cx, |store, _| store.asking.put_off.retain(|matter| all.contains(matter)));
    }
    let now = store.read(cx);
    if now.asking.now.is_none()
        && let Some(matter) = all.into_iter().find(|matter| matter.comes_up(now))
    {
        crate::dialogs::open(DialogKind::Redundancy(matter), store, host, window, cx);
    }
}

pub struct MatterDialog {
    store: Entity<Store>,
    matter: Matter,
    /// The operator has opened it for this: it stays while cues run.
    opened: bool,
    /// When it began to ask this.
    since: Instant,
    focus: FocusHandle,
    close: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for MatterDialog {}

impl MatterDialog {
    pub fn new(store: Entity<Store>, matter: Matter, cx: &mut Context<Self>) -> Self {
        let opened = store.update(cx, |store, cx| {
            store.asking.now = Some(matter);
            cx.notify();
            store.asking.opened.take() == Some(matter)
        });
        let subscriptions = vec![
            cx.observe(&store, |this: &mut Self, store, cx| this.follow(&store, cx)),
            cx.on_release(|this, cx| {
                this.store.update(cx, |store, cx| {
                    store.asking.now = None;
                    cx.notify();
                });
            }),
        ];
        Self {
            store,
            matter,
            opened,
            since: cx.background_executor().now(),
            focus: cx.focus_handle(),
            close: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// Goes with its reason, or on to what is more urgent.
    fn follow(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let now = store.read(cx);
        let all = Matter::all(now);
        let first = all.iter().copied().find(|matter| *matter == self.matter || matter.comes_up(now));
        let covers = now.operated() && !now.state.is_idle();
        let stays = |matter: &Matter| !covers || self.opened && *matter == self.matter;
        match first.filter(stays) {
            None => cx.emit(DismissEvent),
            Some(matter) if matter != self.matter => {
                (self.matter, self.opened, self.since) = (matter, false, cx.background_executor().now());
                store.update(cx, |store, _| store.asking.now = Some(matter));
                cx.notify();
            }
            Some(_) => cx.notify(),
        }
    }

    fn put_off(&mut self, cx: &mut Context<Self>) {
        let matter = self.matter;
        self.store.update(cx, |store, _| store.asking.put_off.push(matter));
        cx.emit(DismissEvent);
    }

    fn call(&self, call: Call, cx: &mut Context<Self>) {
        self.store.read(cx).send(|reply| Request::Redundancy(call, reply), cx);
    }

    /// `button` with what it does, if it is meant.
    fn does(
        &self,
        button: Button,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        button.on_click(cx.listener(move |this, _, window, cx| {
            let now = cx.background_executor().now();
            if now.saturating_duration_since(this.since) >= GUARD {
                act(this, window, cx);
            }
        }))
    }

    fn calls(&self, button: Button, call: Call, cx: &mut Context<Self>) -> Button {
        self.does(button, move |this, _, cx| this.call(call.clone(), cx), cx)
    }

    fn take_over(&self, cx: &mut Context<Self>) -> Button {
        let button =
            filled("matter-take-over", color::VAMP, color::BACKUP_FG).labelled(t!("redundancy.take_over"));
        self.calls(button, Call::TakeOver { by_control: false }, cx)
    }

    fn trouble(&self, cx: &mut Context<Self>) -> Option<Content> {
        let store = self.store.read(cx);
        let state = store.state.redundancy.clone();
        let show = store.show.as_ref();
        let trouble = state.trouble?;
        let (title, text_) = texts::failure_question(trouble.failure, &other(&state), trouble.since);
        let mut lines = Vec::new();
        if let Some(last) = state.last_command {
            let what = texts::commanded_text(last.what, show);
            lines.push((
                Tone::Plain,
                t!("redundancy.last_received", what = what, time = texts::clock(last.at)),
            ));
        }
        let playing = store.state.active.iter().filter_map(|active| {
            let show = show?;
            let cue = show.cue(active.cue)?;
            Some(crate::cue::cue_name(&jq_core::CueName::of(&show.view.show, cue)))
        });
        let playing = named(playing.collect());
        lines.push((
            Tone::Plain,
            match playing {
                Some(cues) => t!("redundancy.playing_here", cues = cues),
                None => t!("redundancy.nothing_playing"),
            },
        ));
        let unsent = state.unsent.iter().map(|unsent| crate::cue::cue_name(&unsent.name));
        if let Some(cues) = named(unsent.collect()) {
            lines.push((Tone::Warning, t!("redundancy.not_sent", cues = cues)));
        }
        let wait = outline("matter-wait", true).labelled(t!("redundancy.keep_waiting"));
        let wait = self.calls(wait, Call::KeepWaiting, cx);
        Some(Content {
            title,
            body: paragraph(text_).child(said("matter-said", lines)),
            buttons: vec![wait, self.take_over(cx)],
            closes: false,
        })
    }

    fn restarted(&self, cx: &mut Context<Self>) -> Content {
        let name = other(&self.store.read(cx).state.redundancy);
        let wait = outline("matter-wait", true).labelled(t!("redundancy.restarted.wait"));
        let follow = outline("matter-follow", true).labelled(t!("redundancy.restarted.follow"));
        Content {
            title: t!("redundancy.restarted.title"),
            body: paragraph(t!("redundancy.restarted.text", name = name)),
            buttons: vec![
                self.does(wait, |this, _, cx| this.put_off(cx), cx),
                self.calls(follow, Call::Answer(Answer::Follow), cx),
                self.take_over(cx),
            ],
            closes: false,
        }
    }

    fn version(&self, cx: &mut Context<Self>) -> Option<Content> {
        let state = self.store.read(cx).state.redundancy.clone();
        let Some(Question::Version { mine, theirs, diverged }) = state.question else { return None };
        let name = other(&state);
        let (title, text_) = if diverged {
            (t!("redundancy.version.diverged"), t!("redundancy.version.both", name = name))
        } else {
            let text_ = t!("redundancy.version.changes", count = theirs.changes, name = name);
            (t!("redundancy.version.newer", name = name), text_)
        };
        let line = |who: String, version: VersionInfo| {
            (Tone::Plain, t!("redundancy.version.changed", who = who, time = date_time_short(version.at)))
        };
        let lines = vec![line(name.clone(), theirs), line(t!("redundancy.version.here"), mine)];
        let own = outline("matter-mine", true).labelled(t!("redundancy.version.use_mine"));
        let theirs = primary("matter-theirs").labelled(t!("redundancy.version.use_theirs", name = name));
        Some(Content {
            title,
            body: paragraph(text_)
                .child(said("matter-said", lines))
                .child(div().text_color(rgb(color::MUTED_FOREGROUND)).child(t!("redundancy.version.kept"))),
            buttons: vec![
                self.calls(own, Call::Answer(Answer::Mine), cx),
                self.calls(theirs, Call::Answer(Answer::Theirs), cx),
            ],
            closes: true,
        })
    }

    fn folder(&self, cx: &mut Context<Self>) -> Option<Content> {
        let state = self.store.read(cx).state.redundancy.clone();
        let FolderQuestion { show, files, bytes, gone, trial, error } =
            state.media.as_ref()?.question.clone()?;
        let title = match &gone {
            Some(_) => t!("redundancy.folder.gone_title"),
            None => t!("redundancy.folder.title", show = show),
        };
        let text_ = match gone {
            Some(folder) => t!("redundancy.folder.gone", folder = folder.display()),
            None => {
                t!("redundancy.folder.text", count = files, name = other(&state), size = file_size(bytes))
            }
        };
        let mut body = paragraph(text_);
        let path = trial.as_ref().map(|trial| trial.folder.clone());
        let label = path.as_ref().map(|path| path.display().to_string());
        let choose = outline("matter-choose", true).labelled(t!("redundancy.folder.choose"));
        let choose = self.does(choose, |this, window, cx| this.pick(Call::TryFolder, window, cx), cx);
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space(2.0))
                .children(label.map(|label| {
                    div()
                        .id("matter-folder")
                        .flex_1()
                        .flex_basis(space(60.0))
                        .min_w_0()
                        .rounded(radius::LG)
                        .border_1()
                        .border_color(rgb(color::LINE_STRONG))
                        .bg(rgb(color::CANVAS))
                        .px(space(2.5))
                        .py(space(1.5))
                        .break_all()
                        .child(label)
                        .test_support()
                }))
                .child(choose),
        );
        let mut usable = false;
        let mut again = None;
        if let Some(trial) = &trial {
            body = body.child(said("matter-trial", texts::trial_text(trial)));
            usable = trial.media.is_some() && trial.error.is_none() && !trial.is_short();
            if !trial.done {
                let done = t!("redundancy.trial.comparing", done = trial.compared, count = files);
                body = body.child(div().text_color(rgb(color::MUTED_FOREGROUND)).child(done));
            } else if trial.is_short() {
                let folder = trial.folder.clone();
                let button = outline("matter-again", true).labelled(t!("redundancy.folder.again"));
                again = Some(self.calls(button, Call::TryFolder(folder), cx));
            }
        }
        if let Some(error) = &error {
            body = body.child(said("matter-error", vec![(Tone::Warning, texts::no_folder_text(error))]));
        }
        let copy = outline("matter-copy", true).labelled(t!("redundancy.folder.copy_all"));
        let copy = self.does(copy, |this, window, cx| this.pick(Call::CopyAll, window, cx), cx);
        let accept = primary("matter-accept").labelled(t!("redundancy.folder.use")).disabled(!usable);
        let accept = self.calls(accept, Call::AcceptFolder, cx);
        Some(Content {
            title,
            body,
            buttons: [copy].into_iter().chain(again).chain([accept]).collect(),
            closes: true,
        })
    }

    /// Asks for a folder and does with it what `call` says.
    fn pick(&mut self, call: fn(std::path::PathBuf) -> Call, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let title = Some(t!("redundancy.folder.pick"));
        let chosen = pick::folder(&store, Pick { title, filter: None, start: None }, window, cx);
        cx.spawn(async move |this, cx| {
            if let Some(folder) = chosen.await {
                let _ = this.update(cx, |this, cx| this.call(call(folder), cx));
            }
        })
        .detach();
    }
}

struct Content {
    title: String,
    body: Div,
    /// The last one is what most will choose.
    buttons: Vec<Button>,
    /// It can be put off, by the ×.
    closes: bool,
}

/// At most [`NAMED`] of `names`; `None` without any.
fn named(names: Vec<String>) -> Option<String> {
    let more = names.len().saturating_sub(NAMED);
    let shown = names.into_iter().take(NAMED).collect::<Vec<_>>().join(", ");
    (!shown.is_empty()).then(|| if more > 0 { format!("{shown} +{more}") } else { shown })
}

fn paragraph(text_: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space(3.0))
        .p(space(4.0))
        .text(text::arbitrary(13.0))
        .text_color(rgb(color::FG))
        .child(text_)
}

fn said(id: &'static str, lines: Vec<texts::Said>) -> AnyElement {
    let line = |(tone, text_)| {
        let colour = match tone {
            Tone::Good => color::GO,
            Tone::Plain => color::FG_2,
            Tone::Warning => color::FADE_SOFT,
        };
        div().text_color(rgb(colour)).child(text_)
    };
    let told = SharedString::from(crate::format::joined(lines.iter().map(|(_, text_)| text_.clone())));
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(told)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(lines.into_iter().map(line))
        .test_support()
        .into_any_element()
}

impl DialogView for MatterDialog {
    fn label(&self, _: &App) -> SharedString {
        self.matter.short().into()
    }

    /// The dialog itself, so that no key answers it.
    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.matter, Matter::Version | Matter::Folder) {
            self.put_off(cx);
        }
    }

    fn closes_on_escape(&self, _: &App) -> bool {
        matches!(self.matter, Matter::Version | Matter::Folder)
    }

    fn alert(&self) -> bool {
        true
    }
}

impl Render for MatterDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.matter {
            Matter::Trouble => self.trouble(cx),
            Matter::Restarted => Some(self.restarted(cx)),
            Matter::Version => self.version(cx),
            Matter::Folder => self.folder(cx),
        };
        // (On its way out, as its reason is gone.)
        let Some(content) = content else { return div().into_any_element() };
        let header = dialog_header(content.title);
        let header = if content.closes { header.child(closer(&self.close, cx)) } else { header };
        let buttons = content.buttons.into_iter().map(|button| button.min_h(space(9.0)));
        dialog_box("matter-dialog", px(WIDTH), window)
            .track_focus(&self.focus)
            .child(header)
            .child(div().id("matter-body").min_h_0().overflow_y_scroll().child(content.body))
            .child(dialog_footer().children(buttons))
            .test_support()
            .into_any_element()
    }
}
