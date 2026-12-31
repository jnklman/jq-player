//! The card of the selected mark: whether it is a place to jump to or a trigger, its time, and of a trigger what it
//! starts, on which passes, and what is wrong with it. An item of a playlist has triggers only.

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Stateful, Window, div, px, rgb};
use jq_backend::session::WorkingDraft;
use jq_show::{CueId, CueStart, Mark, MarkPlace, MarkTrigger, Repeat, TriggerId};

use super::selection::{Panel, TIME};
use super::{Look, WaveformDialog, column};
use crate::assets::Icon;
use crate::cue_picker::trigger_select;
use crate::i18n::t;
use crate::keys::PlayerKey;
use crate::own_cues::{self, OwnPlace};
use crate::theme::{color, space};
use crate::triggers::{self, TriggerLook};
use crate::waveform::Times;
use crate::waveform::selection::Selection;
use crate::widgets::{Tip, Toggle, ToggleLook, field, toggle_group_with};

/// Widths of the picker of the cue and of the field for the passes (px).
const STARTS: f32 = 240.0;
const PASSES: f32 = 120.0;

impl WaveformDialog {
    pub(super) fn mark_panel(
        &self,
        times: &Times,
        i: usize,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panel> {
        let mark = times.marks.get(i)?;
        let duration = self.timeline.read(cx).duration(cx);
        let time = self.seconds(
            "wf-mark",
            t!("wave.time_s"),
            String::new(),
            Some(mark.at),
            (duration > 0.0).then_some(duration),
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.set_mark(i, v, cx);
                }
            },
            window,
            cx,
        );
        // An item of a playlist has triggers only.
        let function = self.item.is_none().then(|| self.function(i, mark, locked, window, cx));
        let mut fields: Vec<Div> = function.into_iter().collect();
        fields.push(column(t!("wave.time_s"), TIME, time));
        let Some(trigger) = mark.as_trigger() else {
            let number = times.jumps().take_while(|(at, _)| *at < i).count() + 1;
            return Some(Panel {
                title: t!("wave.mark", number = number),
                note: String::new(),
                colour: rgb(color::PRIMARY).into(),
                fields,
                text: t!("wave.mark_text"),
                problems: Vec::new(),
                actions: self.mark_actions(t!("wave.remove_mark"), locked, cx),
            });
        };
        let sound = self.sound_with(times, cx)?;
        let file = Some(self.file_secs(cx)).filter(|secs| *secs > 0.0);
        // Those of an item count with the passes of its playlist.
        let of_item = self.item_repeats(cx).map(|repeats| repeats != Repeat::Off);
        let passes = of_item.unwrap_or_else(|| triggers::has_passes(&sound, mark.at, file));
        let place = MarkPlace { item: self.index(), at: mark.at };
        let (look, problems) = {
            let show = &self.store.read(cx).show.as_ref()?.view.show;
            (
                TriggerLook::of(show, trigger),
                triggers::problems(show, self.cue, place.item, &sound, file, mark),
            )
        };
        let mut problems = problems;
        if let Some(show) = self.store.read(cx).show.as_ref() {
            problems.extend(own_cues::problems(show, self.cue, place, trigger, &self.told));
        }
        fields.extend(self.starts_field(trigger, locked, cx));
        if passes {
            fields.push(self.passes_field(trigger, locked, window, cx));
        }
        Some(Panel {
            title: t!("wave.trigger"),
            note: String::new(),
            colour: rgb(look.colour).into(),
            fields,
            text: match of_item {
                Some(true) => t!("wave.trigger_passes_item_text"),
                None if passes => t!("wave.trigger_passes_text"),
                _ => t!("wave.trigger_text"),
            },
            problems,
            actions: self.mark_actions(t!("wave.remove_trigger"), locked, cx),
        })
    }

    /// The switch between a place to jump to and a trigger.
    fn function(
        &self,
        i: usize,
        mark: &Mark,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let this = cx.entity().downgrade();
        let items = vec![
            Toggle { value: false, label: t!("wave.function_jump").into() },
            Toggle { value: true, label: t!("wave.trigger").into() },
        ];
        let look = ToggleLook { small: false, disabled: locked };
        let switch = toggle_group_with(
            "wf-mark-function",
            items,
            Some(!mark.is_jump()),
            look,
            move |trigger, _, cx| {
                let _ = this.update(cx, |this, cx| this.set_mark_trigger(i, trigger, cx));
            },
            window,
            cx,
        );
        // Its frame is 1 px taller at each side than the fields it stands beside.
        field(t!("wave.function"), div().my(px(-1.0)).child(switch)).flex_none()
    }

    /// The cue a trigger starts, one of the list or its own, with the buttons for that.
    fn starts_field(&self, trigger: &MarkTrigger, locked: bool, cx: &mut Context<Self>) -> Option<Div> {
        let this = cx.entity().downgrade();
        let (id, own) = (trigger.id, self.cue);
        let picker = trigger_select(
            "wf-trigger-starts",
            self.store.read(cx).show.as_ref()?,
            trigger,
            |cue| cue.id == own,
            locked,
            t!("board.starts"),
            move |next: CueId, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.change(
                        |times| {
                            triggers::change(&mut times.marks, id, |own| {
                                own.starts = Some(CueStart::Link(next))
                            })
                        },
                        cx,
                    )
                });
            },
        );
        let buttons = own_cues::buttons(0, trigger, self.own_place(id, cx), false, locked, &self.store, cx);
        let control = div()
            .flex()
            .gap(space(1.5))
            .child(div().w(px(STARTS)).flex_none().child(picker))
            .children(buttons);
        Some(div().flex_none().child(field(t!("board.starts"), control)))
    }

    /// The place of trigger `id` in the draft, for its own cue.
    pub(in crate::dialogs) fn own_place(&self, id: TriggerId, cx: &mut Context<Self>) -> OwnPlace {
        let (from, to) = (cx.entity().downgrade(), cx.entity().downgrade());
        let given = self.drafted.clone();
        let host = move |cx: &App| {
            let this = from.upgrade()?;
            let this = this.read(cx);
            given.set(true);
            Some((this.drafted_cue(cx)?, this.brought.clone()))
        };
        let taken = move |draft: WorkingDraft, cx: &mut App| {
            let _ = to.update(cx, |this, cx| this.take_own(id, draft, cx));
        };
        OwnPlace::in_draft(id, host, taken)
    }

    /// Puts the own cue of trigger `id` into the draft, as one step.
    fn take_own(&mut self, id: TriggerId, draft: WorkingDraft, cx: &mut Context<Self>) {
        let WorkingDraft { own, brought, problems } = draft;
        // Not undone with the cue: a redo needs it again, and what is not used is left out in the end.
        self.brought = brought;
        self.told.retain(|(cue, _)| *cue != own);
        self.told.push((own.clone(), problems));
        self.change(
            |times| {
                triggers::change(&mut times.marks, id, |trigger| {
                    trigger.starts = Some(CueStart::Own(Box::new(own)));
                })
            },
            cx,
        );
    }

    fn passes_field(
        &self,
        trigger: &MarkTrigger,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let this = cx.entity().downgrade();
        let id = trigger.id;
        let set = move |passes, cx: &mut gpui_kit::App| {
            let _ = this.update(cx, |this, cx| {
                this.change(|times| triggers::change(&mut times.marks, id, |own| own.passes = passes), cx)
            });
        };
        column(t!("triggers.passes"), PASSES, triggers::passes_field(trigger, locked, set, window, cx))
    }

    /// What can be done with a mark; `remove` names its removal.
    fn mark_actions(&self, remove: String, locked: bool, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        vec![
            self.action(
                "wf-mark-split",
                Look::Plain,
                Some(Icon::Scissors),
                t!("wave.split_here"),
                Tip::new(t!("wave.split_at_mark_tip")),
                !locked && self.file_secs(cx) > 0.0,
                |this, cx| {
                    if let Selection::Mark(i) = this.selection(cx)
                        && let Some(at) = this.draft.marks.get(i).map(|mark| mark.at)
                    {
                        this.split(at, cx);
                    }
                },
                cx,
            ),
            self.action(
                "wf-mark-remove",
                Look::Danger,
                Some(Icon::Trash),
                remove.clone(),
                Tip::new(remove).keys(PlayerKey::Remove.name()),
                !locked,
                Self::remove_selected,
                cx,
            ),
        ]
    }
}
