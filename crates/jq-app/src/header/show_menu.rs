//! The popover under the show's name: settings of the open show. Its name (renamed with Enter or the check button) and
//! folder, the show-mode lock; the setup rows (busses, inputs, devices, stopwatches with their counts); exclusive mode
//! (what a starting cue does to the others); how cue numbers read; the level limits; normalization; the frame rate of
//! timecode; tidying the media folder. Every change is an edit of the show, sent at once; show mode locks all but the lock.
//!
//! The setup rows open their dialogs; "clean up media folder" and new level limits that
//! would change cues ask first ([`crate::dialogs::question`]).

use crate::widgets::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render,
    ScrollHandle, SharedString, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::{CueId, FrameRate, LevelChanges, LevelLimits, ShowPreset};

use crate::assets::Icon;
use crate::cue::cue_label;
use crate::dialogs::DialogKind;
use crate::dialogs::question::{Answer, Ask};
use crate::i18n::t;
use crate::show_settings::{Change, SettingsFields, SettingsOwner, heading, section};
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, space, text};
use crate::timecode::rate_text;
use crate::widgets::{
    Choice, Tip, TipExt, field, ghost, hint, icon, in_step_run, outline, outline_content, popover_panel,
    primary, scrolling_panel, select, step_run, switch_field, text_input,
};

pub struct ShowMenu {
    store: Entity<Store>,
    focus: FocusHandle,
    name: Entity<InputState>,
    fields: SettingsFields,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for ShowMenu {}

impl Focusable for ShowMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The name may be changed to `typed`: not in show mode, not empty, not the same.
pub fn can_rename(typed: &str, current: &str, locked: bool) -> bool {
    let typed = typed.trim();
    !locked && !typed.is_empty() && typed != current
}

/// The question before new level limits change cues or busses: which are lowered to the new maximum (a bus has one of
/// its own) and which fall silent, six named at most each. `None` when nothing changes. Answer 1 applies.
pub fn limits_question(store: &Store, limits: LevelLimits, changes: &LevelChanges) -> Option<Ask> {
    let names = |labels: &[String]| {
        if labels.len() > 6 {
            format!("{} … ({})", labels[..6].join(", "), labels.len())
        } else {
            labels.join(", ")
        }
    };
    let label = |id: &CueId| {
        store.show.as_ref().and_then(|show| show.cue(*id)).map_or_else(|| "?".to_owned(), cue_label)
    };
    let cues = |ids: &[CueId]| ids.iter().map(label).collect::<Vec<_>>();
    let mut lines = Vec::new();
    // What cues fade a bus to has the limit of busses.
    let on_busses = [changes.capped_busses.clone(), cues(&changes.capped_bus_fades)].concat();
    for (max_db, capped) in [(limits.max_db, &cues(&changes.capped)), (limits.of_busses().max_db, &on_busses)]
    {
        if !capped.is_empty() {
            let level = crate::format::db(Some(max_db));
            lines.push(t!("commands.limits_capped", level = level, cues = names(capped)));
        }
    }
    for silenced in [&cues(&changes.silenced), &changes.silenced_busses] {
        if !silenced.is_empty() {
            lines.push(t!("commands.limits_silenced", cues = names(silenced)));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(Ask {
        title: t!("commands.limits_title"),
        text: format!("{}\n\n{}", lines.join("\n"), t!("commands.limits_undoable")),
        answers: vec![Answer::focused(t!("common.cancel")), Answer::new(t!("commands.limits_apply"))],
        escape: Some(0),
    })
}

impl SettingsOwner for ShowMenu {
    fn settings(&self, cx: &App) -> Option<ShowPreset> {
        self.store.read(cx).show.as_ref().map(|show| ShowPreset::of(&show.view.show))
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        match change {
            Change::Exclusive(exclusive) => self.edit(EditOp::SetExclusive { exclusive }, cx),
            Change::Numbering(numbering) => self.edit(EditOp::SetNumbering { numbering }, cx),
            Change::Limits(limits) => self.set_limits(limits, cx),
            Change::Normalization { target, on_import } => {
                self.edit(EditOp::SetNormalization { target, on_import }, cx);
            }
        }
    }
}

impl ShowMenu {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = store.read(cx).show.as_ref().map(|show| show.view.name.clone()).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            // Its name field holds the old show's name.
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if *event == StoreEvent::ShowReplaced {
                    cx.emit(DismissEvent);
                }
            }),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => this.rename(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let fields = SettingsFields::new(store.clone(), window, cx);
        Self {
            store,
            focus: cx.focus_handle(),
            name,
            fields,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn edit(&self, op: EditOp, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    }

    /// Sets the level limits, at once when no cue changes by it; otherwise it asks first, naming the cues that would be
    /// lowered or silenced. Cancelled or refused, the fields show the limits again.
    fn set_limits(&mut self, limits: LevelLimits, cx: &mut Context<Self>) {
        let store = self.store.clone();
        // Stepped quickly, the limits are one undo step, though sent only once checked.
        let run = step_run(cx);
        let answer = store.read(cx).request(|reply| Request::CheckLevelLimits(limits, reply), cx);
        cx.spawn(async move |this, cx| {
            let changes = match answer.await {
                Some(Ok(changes)) => Some(changes),
                Some(Err(e)) => {
                    store.update(cx, |store, cx| store.fail(e, cx));
                    None
                }
                None => None,
            };
            let question = changes
                .as_ref()
                .and_then(|changes| store.read_with(cx, |store, _| limits_question(store, limits, changes)));
            let apply = match (changes, question) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(_), Some(question)) => {
                    store.update(cx, |store, cx| store.ask(question, cx)).await == Some(1)
                }
            };
            let _ = this.update(cx, |this, cx| {
                if apply {
                    in_step_run(run, cx, |cx| this.edit(EditOp::SetLevelLimits { limits }, cx));
                }
                // Shown again from the show.
                cx.notify();
            });
        })
        .detach();
    }

    /// "Clean up media folder": the popover closes, the rest asks in dialogs.
    fn clean_media(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        let store = self.store.clone();
        cx.spawn(async move |_, cx| crate::media::clean_media_folder(&store, cx).await).detach();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value().trim().to_owned();
        let store = self.store.read(cx);
        let Some(view) = store.show.as_ref().map(|show| &show.view) else {
            return;
        };
        if !can_rename(&typed, &view.name, store.locked()) {
            return;
        }
        let answer = self.store.read(cx).request(|reply| Request::Rename(typed, reply), cx);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| match result {
                Some(Ok(_)) => cx.emit(DismissEvent),
                Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                None => {}
            });
        })
        .detach();
    }

    /// The lock that marks what show mode keeps from being edited, with its tooltip.
    fn lock(id: &'static str, tip: String) -> AnyElement {
        div()
            .id(id)
            .flex()
            .text_color(rgb(color::MUTED_FOREGROUND))
            .aria_label(SharedString::from(tip.clone()))
            .with_tip(Tip::new(tip))
            .child(icon(Icon::LockSimple, px(12.0)))
            .into_any_element()
    }

    /// A row that opens a dialog (a ghost button in `fg`, its content at the start, with its icon, a count and a caret,
    /// or the lock where show mode keeps it shut). The caller makes a click open it ([`Self::open`]).
    fn row(
        id: &'static str,
        glyph: Icon,
        label: String,
        count: Option<usize>,
        disabled: bool,
        locked: bool,
    ) -> Button {
        let muted = rgb(color::MUTED_FOREGROUND);
        let end = if disabled && locked { Icon::LockSimple } else { Icon::CaretRight };
        ghost(id, !disabled).accessibility_label(label.clone()).min_h(space(8.0)).w_full().child(
            outline_content()
                .w_full()
                .px(space(2.0))
                .text_color(rgb(color::FG))
                .child(div().flex().text_color(muted).child(icon(glyph, px(16.0))))
                .child(label)
                .children(
                    count.map(|count| {
                        div().ml_auto().text(text::XS).text_color(muted).child(count.to_string())
                    }),
                )
                .child(
                    div()
                        .flex()
                        .when(count.is_none(), |this| this.ml_auto())
                        .text_color(muted)
                        .child(icon(end, px(12.0))),
                ),
        )
    }

    /// Opens a dialog: the menu closes, the dialog opens.
    fn open(&mut self, kind: DialogKind, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        self.store.update(cx, |store, cx| store.open_dialog(kind, cx));
    }
}

impl Render for ShowMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let Some(view) = store.show.as_ref().map(|show| &show.view) else {
            return popover_panel("show-panel", t!("header.show"), &self.focus, cx)
                .w(space(80.0))
                .test_support();
        };
        let (locked, operated) = (store.locked(), store.operated());
        let show = view.show.clone();
        let (name, path) = (view.name.clone(), view.path.display().to_string());
        let settings = ShowPreset::of(&show);
        self.fields.show(&settings, locked, window, cx);
        let typed = self.name.read(cx).value().to_string();
        let renamable = can_rename(&typed, &name, locked);
        let lock = |id: &'static str, tip: Option<String>| {
            locked.then(|| Self::lock(id, tip.unwrap_or_else(|| t!("showmenu.locked_tip"))))
        };

        // Identity of the show and the lock, which can be lifted in show mode too.
        let rename = renamable.then(|| {
            primary("rename")
                .accessibility_label(t!("showmenu.rename"))
                .size(space(8.0))
                .flex_none()
                .with_tip(Tip::new(t!("showmenu.rename")).keys(t!("key.enter")))
                .on_click(cx.listener(|this, _, _, cx| this.rename(cx)))
                .child(icon(Icon::Check, px(19.2)))
        });
        let store = self.store.clone();
        let lock_mode = switch_field(
            "lock-mode",
            show.show_mode_locked,
            !operated,
            t!("showmenu.lock_mode"),
            move |locked, _, cx| {
                store.update(cx, |store, cx| store.edit(EditOp::LockShowMode { locked }, |_, _| {}, cx))
            },
            window,
            cx,
        );
        let identity = div()
            .flex()
            .flex_col()
            .gap(space(2.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(field(
                        div()
                            .flex()
                            .items_center()
                            .gap(space(1.5))
                            .child(t!("showmenu.name"))
                            .children(lock("name-lock", None)),
                        div()
                            .flex()
                            .gap(space(1.5))
                            .child(text_input(&self.name, locked).aria_label(t!("showmenu.name")))
                            .children(rename),
                    ))
                    .child(hint(path).break_all()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(lock_mode)
                    .child(hint(t!("showmenu.lock_mode_hint"))),
            );

        let setup = section(1.0)
            .child(heading(t!("showmenu.setup"), lock("setup-lock", Some(t!("showmenu.view_only"))), window))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .mx(space(-2.0))
                    .child(
                        Self::row(
                            "busses",
                            Icon::SpeakerHigh,
                            t!("busses.title"),
                            Some(show.busses.len()),
                            false,
                            locked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open(DialogKind::Busses, cx))),
                    )
                    .child(
                        Self::row(
                            "inputs",
                            Icon::Microphone,
                            t!("inputs.title"),
                            Some(show.inputs.len()),
                            false,
                            locked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open(DialogKind::Inputs, cx))),
                    )
                    .child(
                        Self::row(
                            "devices",
                            Icon::Network,
                            t!("devices.title"),
                            Some(show.devices.len()),
                            false,
                            locked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open(DialogKind::Devices, cx))),
                    )
                    .child(
                        Self::row(
                            "stopwatches",
                            Icon::Timer,
                            t!("stopwatches.title"),
                            Some(show.stopwatches.len()),
                            false,
                            locked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open(DialogKind::Stopwatches, cx))),
                    ),
            );

        let cue_start = self.fields.cue_start(&settings, locked, lock("start-lock", None), window, cx);
        let numbers = self.fields.numbering(&settings, locked, lock("numbers-lock", None), window, cx);
        let level_limits = self.fields.limits(lock("limits-lock", None), window);

        let ids: Vec<_> = show.roots().map(|cue| cue.id).collect();
        let normalization = self
            .fields
            .normalization(&settings, locked, lock("normalization-lock", None), window, cx)
            .child(outline("normalize-all", !locked).labelled(t!("showmenu.normalize_all")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.edit(EditOp::Normalize { ids: ids.clone() }, cx);
                }),
            ));

        let store = self.store.clone();
        let rate = select(
            "timecode-rate",
            FrameRate::ALL.map(|rate| Choice::new(rate, rate_text(rate))).into(),
            &show.timecode_rate,
            locked,
            t!("showmenu.timecode_rate"),
            move |rate, _, cx| {
                store.update(cx, |store, cx| store.edit(EditOp::SetTimecodeRate { rate }, |_, _| {}, cx));
            },
        );
        let timecode = section(2.5)
            .child(heading(t!("timecode.title"), lock("timecode-lock", None), window))
            .child(field(t!("showmenu.timecode_rate"), rate))
            .child(hint(t!("showmenu.timecode_hint")).mt(space(-1.0)));

        let clean = div().border_t_1().border_color(rgb(color::LINE)).pt(space(2.0)).child(
            div().flex().flex_col().mx(space(-2.0)).child(
                Self::row("clean-media", Icon::Broom, t!("media.clean_title"), None, locked, locked)
                    .on_click(cx.listener(|this, _, _, cx| this.clean_media(cx))),
            ),
        );

        let content = [
            identity.into_any_element(),
            setup.into_any_element(),
            cue_start.into_any_element(),
            numbers.into_any_element(),
            level_limits.into_any_element(),
            normalization.into_any_element(),
            timecode.into_any_element(),
            clean.into_any_element(),
        ];
        scrolling_panel("show-panel", t!("header.show"), &self.focus, &self.scroll, content, cx)
            .w(space(80.0))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_needs_a_new_name_outside_show_mode() {
        assert!(can_rename(" Neu ", "Alt", false));
        assert!(!can_rename("Alt ", "Alt", false));
        assert!(!can_rename("  ", "Alt", false));
        assert!(!can_rename("Neu", "Alt", true));
    }

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use jq_backend::channel::Backend;

    use crate::model::{ShowModel, View};

    /// Edit mode: exclusive mode, the lock and "normalize all" send their edits; the scope only shows with it on.
    #[gpui_kit::test]
    fn the_settings_send_their_edits(cx: &mut TestAppContext) {
        let mut view = View { name: "Show".into(), ..View::default() };
        view.show.exclusive.on = true;
        let (store, requests) = crate::testing::store_of(view, cx);
        let window = cx.add_window(|window, cx| ShowMenu::new(store, window, cx));
        // Tall enough for the whole menu.
        gpui_kit::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui_kit::size(px(800.0), px(1400.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("scope").is_some());
            assert!(window.try_find("numbering").is_some());
            window.click("exclusive", cx);
            window.click("lock-mode", cx);
            window.click("normalize-all", cx);
        })
        .unwrap();
        let ops: Vec<_> = requests
            .try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect();
        assert!(matches!(&ops[0], EditOp::SetExclusive { exclusive } if !exclusive.on), "{:?}", ops[0]);
        assert!(matches!(ops[1], EditOp::LockShowMode { locked: true }), "{:?}", ops[1]);
        assert!(matches!(ops[2], EditOp::Normalize { .. }), "{:?}", ops[2]);
        cx.run_until_parked();
    }

    /// Another frame rate for timecode is an edit of the show; show mode locks it.
    #[gpui_kit::test]
    fn the_frame_rate_is_set(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        for show_mode in [false, true] {
            let mut view = View::default();
            view.settings.show_mode = show_mode;
            let (store, requests) = crate::testing::store_of(view, cx);
            let window = cx.add_window(|window, cx| ShowMenu::new(store, window, cx));
            gpui_kit::VisualTestContext::from_window(window.into(), cx)
                .simulate_resize(gpui_kit::size(px(800.0), px(1800.0)));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("timecode-rate", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let first = window.try_find(("menu-item", 0usize)).is_some();
                assert_eq!(first, !show_mode, "the choices open");
                if first {
                    window.click(("menu-item", 0usize), cx);
                }
            })
            .unwrap();
            // Taken before anything waits for the answers, which never come.
            let rates: Vec<_> = requests
                .try_iter()
                .filter_map(|request| match request {
                    Request::Edit(op, _) => match *op {
                        EditOp::SetTimecodeRate { rate } => Some(rate),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            let first = (!show_mode).then_some(FrameRate::ALL[0]);
            assert_eq!(rates, first.into_iter().collect::<Vec<_>>());
            cx.run_until_parked();
        }
    }

    /// The setup rows open their dialogs, also in show mode, where those can only be viewed.
    #[gpui_kit::test]
    fn the_setup_rows_open_their_dialogs(cx: &mut TestAppContext) {
        let mut view = View::default();
        view.settings.show_mode = true;
        let (store, _requests) = crate::testing::store_of(view, cx);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::OpenDialog(kind) = event {
                    opened.borrow_mut().push(*kind);
                }
            })
        });
        let window = cx.add_window(|window, cx| ShowMenu::new(store, window, cx));
        gpui_kit::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui_kit::size(px(800.0), px(1400.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["busses", "inputs", "devices", "stopwatches"] {
                window.click(id, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        let kinds = [DialogKind::Busses, DialogKind::Inputs, DialogKind::Devices, DialogKind::Stopwatches];
        assert_eq!(opened.take(), kinds);
    }

    /// Cues lowered or silenced are named by their label, six at most with the count; nothing changes: no question.
    #[test]
    fn the_limits_question_names_the_cues() {
        use jq_show::{Cue, CueKind, SoundCue};
        let cues: Vec<Cue> = (1..=8)
            .map(|n| {
                let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
                cue.number = n.to_string();
                cue
            })
            .collect();
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let mut view = View::default();
        view.show.cues = cues;
        let (tx, _requests) = std::sync::mpsc::channel();
        let store = Store::new(Backend::new(tx), Some(ShowModel::new(view)));
        let limits = LevelLimits { min_db: -60.0, max_db: 0.0 };
        let none = LevelChanges::default();
        assert!(limits_question(&store, limits, &none).is_none());
        let changes = LevelChanges { capped: ids.clone(), silenced: vec![ids[1]], ..LevelChanges::default() };
        let question = limits_question(&store, limits, &changes).expect("a question");
        let capped = t!(
            "commands.limits_capped",
            level = crate::format::db(Some(0.0)),
            cues = "1, 2, 3, 4, 5, 6 … (8)"
        );
        let silenced = t!("commands.limits_silenced", cues = "2");
        assert_eq!(
            question.text,
            format!(
                "{capped}
{silenced}

{}",
                t!("commands.limits_undoable")
            )
        );
        assert_eq!((question.answers.len(), question.escape), (2, Some(0)));
        assert!(question.answers[0].focus);

        // Busses are named too, lowered to the maximum of theirs.
        let changes = LevelChanges {
            capped_busses: vec!["Main".into()],
            capped_bus_fades: vec![ids[2]],
            silenced_busses: vec!["Foyer".into(), "Side".into()],
            ..LevelChanges::default()
        };
        let low = LevelLimits { min_db: -60.0, max_db: -10.0 };
        let text = limits_question(&store, low, &changes).expect("a question").text;
        let capped = t!("commands.limits_capped", level = crate::format::db(Some(0.0)), cues = "Main, 3");
        let silenced = t!("commands.limits_silenced", cues = "Foyer, Side");
        assert!(text.starts_with(&format!("{capped}\n{silenced}\n")), "{text}");
    }
}
