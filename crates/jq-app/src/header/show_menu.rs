//! The popover under the show's name (`Header.svelte`'s `Popover.Content` `w-80`, filled by `ShowMenu.svelte`):
//! settings of the open show. Its name (renamed with Enter or the check button) and folder, the show-mode lock; the
//! setup rows (outputs, devices, stopwatches with their counts); what a starting cue does to the others; how cue
//! numbers read; the level limits; normalization; tidying the media folder. Every change is an edit of the show, sent at once; show mode
//! locks all but the lock.
//!
//! The setup rows open their dialogs (outputs, devices, stopwatches); "clean up media folder" and new level limits
//! that would change cues ask first (`QuestionDialog`).

use crate::widgets::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    ScrollHandle, SharedString, Subscription, TestSupportExt, Window, div, font, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::{CueId, LevelLimits, Numbering, OthersAction, OthersEffect, OthersScope};

use crate::assets::Icon;
use crate::cue::cue_label;
use crate::dialogs::DialogKind;
use crate::dialogs::question::{Answer, Ask};
use crate::i18n::t;
use crate::model::LevelChanges;
use crate::store::Store;
use crate::theme::{StyleExt, color, font as fonts, space, text};
use crate::widgets::{
    Choice, NumberEvent, NumberField, NumberSpec, Tip, TipExt, checkbox, field, ghost, hint, icon, outline,
    outline_content, popover_panel, primary, scrolling_panel, select, text_input, tracked,
};

/// Which number field of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    Fade,
    Duck,
    MinDb,
    MaxDb,
    Target,
}

pub struct ShowMenu {
    store: Entity<Store>,
    focus: FocusHandle,
    name: Entity<InputState>,
    fields: Vec<(Number, Entity<NumberField>)>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for ShowMenu {}

impl Focusable for ShowMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The name may be changed to `typed`: not in show mode, not empty, not the same (`canRename`).
pub fn can_rename(typed: &str, current: &str, locked: bool) -> bool {
    let typed = typed.trim();
    !locked && !typed.is_empty() && typed != current
}

/// The question before new level limits change cues (`setLevelLimits`): which cues are lowered to the new maximum and
/// which fall silent, six named at most each. `None` when no cue changes. Answer 1 applies.
pub fn limits_question(store: &Store, limits: LevelLimits, changes: &LevelChanges) -> Option<Ask> {
    let names = |ids: &[CueId]| {
        let labels: Vec<String> = ids
            .iter()
            .map(|id| {
                store.show.as_ref().and_then(|show| show.cue(*id)).map_or_else(|| "?".to_owned(), cue_label)
            })
            .collect();
        if labels.len() > 6 {
            format!("{} … ({})", labels[..6].join(", "), labels.len())
        } else {
            labels.join(", ")
        }
    };
    let mut lines = Vec::new();
    if !changes.capped.is_empty() {
        let level = crate::format::db(Some(limits.max_db));
        lines.push(t!("commands.limits_capped", level = level, cues = names(&changes.capped)));
    }
    if !changes.silenced.is_empty() {
        lines.push(t!("commands.limits_silenced", cues = names(&changes.silenced)));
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

impl ShowMenu {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = store.read(cx).show.as_ref().map(|show| show.view.name.clone()).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let mut subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => this.rename(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let specs = [
            (
                Number::Fade,
                t!("showmenu.fade_secs"),
                NumberSpec { min: Some(0.0), step: 0.5, ..NumberSpec::default() },
            ),
            (
                Number::Duck,
                t!("showmenu.duck_db"),
                NumberSpec { min: Some(-60.0), max: Some(0.0), step: 1.0, ..NumberSpec::default() },
            ),
            (Number::MinDb, t!("showmenu.min_db"), NumberSpec { step: 1.0, ..NumberSpec::default() }),
            (Number::MaxDb, t!("showmenu.max_db"), NumberSpec { step: 1.0, ..NumberSpec::default() }),
            (
                Number::Target,
                t!("showmenu.target_loudness"),
                NumberSpec { min: Some(-40.0), max: Some(-6.0), step: 1.0, ..NumberSpec::default() },
            ),
        ];
        let mut fields = Vec::new();
        for (which, label, spec) in specs {
            let field = cx.new(|cx| NumberField::new(label, spec, window, cx));
            subscriptions.push(cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
                let NumberEvent::Changed(Some(value)) = *event else {
                    return;
                };
                this.set_number(which, value, cx);
            }));
            fields.push((which, field));
        }
        Self {
            store,
            focus: cx.focus_handle(),
            name,
            fields,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn field(&self, which: Number) -> Entity<NumberField> {
        self.fields
            .iter()
            .find(|(number, _)| *number == which)
            .map(|(_, field)| field.clone())
            .expect("a field")
    }

    fn edit(&self, op: EditOp, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    }

    fn set_others(&self, change: impl FnOnce(&mut OthersEffect), cx: &mut Context<Self>) {
        let Some(mut others) = self.store.read(cx).show.as_ref().map(|show| show.view.show.others) else {
            return;
        };
        change(&mut others);
        self.edit(EditOp::SetOthers { others }, cx);
    }

    fn set_number(&mut self, which: Number, value: f64, cx: &mut Context<Self>) {
        let Some(show) = self.store.read(cx).show.as_ref().map(|show| &show.view.show) else {
            return;
        };
        let (limits, on_import) = (show.level_limits, show.normalize_on_import);
        match which {
            Number::Fade => self.set_others(|others| others.fade = value, cx),
            Number::Duck => self.set_others(|others| others.duck_db = value, cx),
            Number::MinDb => self.set_limits(LevelLimits { min_db: value, ..limits }, cx),
            Number::MaxDb => self.set_limits(LevelLimits { max_db: value, ..limits }, cx),
            Number::Target => self.edit(EditOp::SetNormalization { target: value, on_import }, cx),
        }
    }

    /// `setLevelLimits`: applied at once when no cue changes by it; otherwise it asks first, naming the cues that
    /// would be lowered or silenced. Cancelled or refused, the fields show the limits again.
    fn set_limits(&mut self, limits: LevelLimits, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let answer = store.read(cx).request(|reply| Request::CheckLevelLimits(limits, reply), cx);
        cx.spawn(async move |this, cx| {
            let changes = match answer.await {
                Some(Ok(changes)) => serde_json::from_value::<LevelChanges>(changes).ok(),
                Some(Err(e)) => {
                    store.update(cx, |store, cx| store.fail(&e, cx));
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
                    this.edit(EditOp::SetLevelLimits { limits }, cx);
                }
                // Shown again from the show.
                cx.notify();
            });
        })
        .detach();
    }

    /// "Clean up media folder" (`cleanMediaFolder`): the popover closes, the rest asks in dialogs.
    fn clean_media(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        let store = self.store.clone();
        cx.spawn(async move |_, cx| crate::media::clean_media_folder(&store, cx).await).detach();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value().trim().to_owned();
        let Some(view) = self.store.read(cx).show.as_ref().map(|show| &show.view) else {
            return;
        };
        if !can_rename(&typed, &view.name, view.settings.show_mode) {
            return;
        }
        let answer = self.store.read(cx).request(|reply| Request::Rename(typed, reply), cx);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| match result {
                Some(Ok(_)) => cx.emit(DismissEvent),
                Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(&e, cx)),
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

    /// A section's heading: `flex items-center gap-1.5 text-[10.5px] font-semibold tracking-[0.07em]
    /// text-muted-foreground uppercase`, with the lock in show mode.
    fn heading(label: String, lock: Option<AnyElement>, window: &Window) -> AnyElement {
        let size = px(10.5);
        let font = gpui_kit::Font { weight: FontWeight::SEMIBOLD, ..font(fonts::SANS) };
        let caps = label.to_uppercase();
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(tracked(&caps, font, size, px(15.0), size * 0.07, window))
            .children(lock)
            .into_any_element()
    }

    /// A section below a line (`border-t border-line pt-3`).
    fn section(gap: f32) -> gpui_kit::Div {
        div().flex().flex_col().gap(space(gap)).border_t_1().border_color(rgb(color::LINE)).pt(space(3.0))
    }

    /// A row that opens a dialog (`row` snippet: a ghost button `justify-start px-2 text-fg` with its icon, a count
    /// and a caret, or the lock where show mode keeps it shut). The caller makes a click open it ([`Self::open`]).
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

    /// `openDialog`: the menu closes, the dialog opens.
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
        let locked = view.settings.show_mode;
        let show = view.show.clone();
        let (name, path) = (view.name.clone(), view.path.clone());
        let others = show.others;
        let limits = show.level_limits;
        let values = [
            (Number::Fade, others.fade),
            (Number::Duck, others.duck_db),
            (Number::MinDb, limits.min_db),
            (Number::MaxDb, limits.max_db),
            (Number::Target, show.loudness_target),
        ];
        for (which, value) in values {
            self.field(which).update(cx, |field, cx| field.show(Some(value), locked, window, cx));
        }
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
                    .child(hint(path)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(checkbox("lock-mode", show.show_mode_locked, false, t!("showmenu.lock_mode"), {
                        let store = self.store.clone();
                        move |checked, _, cx| {
                            store.update(cx, |store, cx| {
                                store.edit(EditOp::LockShowMode { locked: checked }, |_, _| {}, cx)
                            })
                        }
                    }))
                    .child(hint(t!("showmenu.lock_mode_hint"))),
            );

        let setup = Self::section(1.0)
            .child(Self::heading(
                t!("showmenu.setup"),
                lock("setup-lock", Some(t!("showmenu.view_only"))),
                window,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .mx(space(-2.0))
                    .child(
                        Self::row(
                            "outputs",
                            Icon::SpeakerHigh,
                            t!("outputs.title"),
                            Some(show.outputs.len()),
                            false,
                            locked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open(DialogKind::Outputs, cx))),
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

        let effects = vec![
            Choice::new(OthersAction::None, t!("others.none")),
            Choice::new(OthersAction::FadeStop, t!("others.fade_stop")),
            Choice::new(OthersAction::Duck, t!("others.duck")),
        ];
        let scopes = vec![
            Choice::new(OthersScope::All, t!("options.others_scope.all")),
            Choice::new(OthersScope::Output, t!("options.others_scope.output")),
        ];
        let set_effect = cx.entity().downgrade();
        let set_scope = cx.entity().downgrade();
        let cue_start = Self::section(2.5)
            .child(Self::heading(t!("showmenu.cue_start"), lock("start-lock", None), window))
            .child(field(
                t!("showmenu.other_cues"),
                select(
                    "others",
                    effects,
                    &others.effect,
                    locked,
                    t!("showmenu.other_cues"),
                    move |effect, _, cx| {
                        let _ = set_effect
                            .update(cx, |this, cx| this.set_others(|others| others.effect = effect, cx));
                    },
                ),
            ))
            .when(others.effect != OthersAction::None, |this| {
                this.child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(space(2.0))
                        .child(field(t!("showmenu.fade_secs"), self.field(Number::Fade)))
                        .when(others.effect == OthersAction::Duck, |this| {
                            this.child(field(t!("showmenu.duck_db"), self.field(Number::Duck)))
                        })
                        .child(
                            field(
                                t!("showmenu.scope"),
                                select(
                                    "scope",
                                    scopes,
                                    &others.scope,
                                    locked,
                                    t!("showmenu.scope"),
                                    move |scope, _, cx| {
                                        let _ = set_scope.update(cx, |this, cx| {
                                            this.set_others(|others| others.scope = scope, cx)
                                        });
                                    },
                                ),
                            )
                            .col_span(2),
                        ),
                )
            })
            .child(hint(t!("showmenu.others_hint")).mt(space(-1.0)));

        let schemes = vec![
            Choice::new(Numbering::Decimal, t!("showmenu.numbering.decimal")),
            Choice::new(Numbering::Parts, t!("showmenu.numbering.parts")),
        ];
        let numbers = Self::section(2.5)
            .child(Self::heading(t!("showmenu.numbers"), lock("numbers-lock", None), window))
            .child(field(
                t!("showmenu.numbering"),
                select("numbering", schemes, &show.numbering, locked, t!("showmenu.numbering"), {
                    let menu = cx.entity().downgrade();
                    move |numbering, _, cx| {
                        let _ = menu.update(cx, |this, cx| this.edit(EditOp::SetNumbering { numbering }, cx));
                    }
                }),
            ))
            .child(hint(t!("showmenu.numbering_hint")).mt(space(-1.0)));

        let level_limits = Self::section(2.5)
            .child(Self::heading(t!("showmenu.limits"), lock("limits-lock", None), window))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(space(2.0))
                    .child(field(t!("showmenu.min_db"), self.field(Number::MinDb)))
                    .child(field(t!("showmenu.max_db"), self.field(Number::MaxDb))),
            )
            .child(hint(t!("showmenu.limits_hint")).mt(space(-1.0)));

        let ids: Vec<_> = show.cues.iter().map(|cue| cue.id).collect();
        let (target, on_import) = (show.loudness_target, show.normalize_on_import);
        let normalization = Self::section(2.5)
            .child(Self::heading(t!("showmenu.normalization"), lock("normalization-lock", None), window))
            .child(field(t!("showmenu.target_loudness"), self.field(Number::Target)))
            .child(checkbox("normalize-new", on_import, locked, t!("showmenu.normalize_new"), {
                let store = self.store.clone();
                move |checked, _, cx| {
                    store.update(cx, |store, cx| {
                        store.edit(EditOp::SetNormalization { target, on_import: checked }, |_, _| {}, cx)
                    })
                }
            }))
            .child(hint(t!("showmenu.normalize_hint")).mt(space(-1.0)))
            .child(
                outline("normalize-all", !locked)
                    .accessibility_label(t!("showmenu.normalize_all"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(EditOp::Normalize { ids: ids.clone() }, cx);
                    }))
                    .child(outline_content().child(t!("showmenu.normalize_all"))),
            );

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

    /// Edit mode: the lock and "normalize all" send their edits; the scope only shows with an effect on the others.
    #[gpui_kit::test]
    fn the_settings_send_their_edits(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, requests) = std::sync::mpsc::channel();
        let mut view = View { name: "Show".into(), ..View::default() };
        view.show.others.effect = OthersAction::Duck;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window(|window, cx| ShowMenu::new(store, window, cx));
        // Tall enough for the whole menu.
        gpui_kit::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui_kit::size(px(800.0), px(1400.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("scope").is_some());
            assert!(window.try_find("numbering").is_some());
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
        assert!(matches!(ops[0], EditOp::LockShowMode { locked: true }), "{:?}", ops[0]);
        assert!(matches!(ops[1], EditOp::Normalize { .. }), "{:?}", ops[1]);
        cx.run_until_parked();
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
        let none = LevelChanges { capped: vec![], silenced: vec![] };
        assert!(limits_question(&store, limits, &none).is_none());
        let changes = LevelChanges { capped: ids.clone(), silenced: vec![ids[1]] };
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
    }
}
