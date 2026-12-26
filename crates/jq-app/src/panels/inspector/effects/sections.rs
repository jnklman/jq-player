//! The values of an effect in their order. What it is tuned with last or seldom, the side-chain and the levels without and
//! with it ("Mix"), are sections that start folded and say in their row what they are set to; what is wrong with a
//! side-chain, and what plays otherwise than saved, is said there as well.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, ElementId, MouseButton, Role, SharedString, TestSupportExt, Window, div, rgb};
use jq_core::EffectState;
use jq_show::{Effect, EffectId, EffectKind, EffectType, EffectValue};

use super::super::rows::FieldRow;
use super::fields::now_value;
use super::{ChainView, Change};
use crate::effects::tap::Taps;
use crate::effects::values::{value_label, value_text};
use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    Button, Choice, by_key, commit_typing, fold_row, hint, in_step_run, new_step_run, outline, select_or,
    warning, with_missing,
};

/// A section of an effect that folds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Section {
    /// What the effect goes by, which is not heard.
    SideChain,
    /// The levels of the signal without and with the effect.
    Mix,
}

/// Taps for the time of a delay, and the run in which their edits are one undo step.
#[derive(Default)]
pub(super) struct TapRun {
    taps: Taps,
    run: u64,
}

impl Section {
    /// The section `value` stands in, in an effect of `kind`.
    fn of(kind: EffectType, value: EffectValue) -> Option<Self> {
        match value {
            EffectValue::Dry | EffectValue::Wet => Some(Self::Mix),
            EffectValue::LowCut | EffectValue::HighCut if kind.has_side_chain() => Some(Self::SideChain),
            _ => None,
        }
    }

    fn title(self) -> String {
        match self {
            Self::SideChain => t!("effects.group.side_chain"),
            Self::Mix => t!("effects.group.mix"),
        }
    }

    /// Tells it apart from the others of its effect.
    fn key(self) -> &'static str {
        match self {
            Self::SideChain => "effect-side-chain-section",
            Self::Mix => "effect-mix-section",
        }
    }
}

/// The heading above `value`, where a part of an effect begins that does not fold.
fn heading(kind: EffectType, value: EffectValue) -> Option<String> {
    match (kind, value) {
        // The room itself, and what is heard of it.
        (EffectType::Reverb, EffectValue::Decay) => Some(t!("effects.group.room")),
        (EffectType::Reverb, EffectValue::LowCut) => Some(t!("effects.group.filter")),
        _ => None,
    }
}

impl ChainView {
    /// The rows of the effect at `at`, of an equalizer without those of its bands.
    pub(super) fn sections(
        &mut self,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<FieldRow> {
        let kind = effect.kind.of();
        let mut rows = Vec::new();
        match kind {
            EffectType::Stereo => rows.extend(self.stereo_rows(at, effect, window, cx)),
            EffectType::Gate => rows.push(self.mode_row(at, effect)),
            _ => {}
        }
        let values: Vec<EffectValue> = effect.kind.values().into_iter().map(|(value, _)| value).collect();
        let mut before = None;
        for value in values.into_iter().filter(|value| value.band().is_none()) {
            let section = Section::of(kind, value);
            if section != before {
                // Between how the echoes sound and how loud they are.
                if kind == EffectType::Delay {
                    rows.push(self.ping_pong_row(at, effect, window, cx));
                }
                if let Some(section) = section {
                    rows.push(self.section_row(section, at, effect, playing, window, cx));
                    if section == Section::SideChain && self.is_unfolded(effect.id, section) {
                        rows.push(self.side_chain_row(at, effect, cx));
                    }
                }
                before = section;
            }
            if section.is_some_and(|section| !self.is_unfolded(effect.id, section)) {
                continue;
            }
            if let Some(title) = heading(kind, value) {
                rows.push(FieldRow::bare().child(hint(title).pt(space(1.5))));
            }
            rows.push(self.value_row(at, effect, value, playing, window, cx));
        }
        rows
    }

    fn is_unfolded(&self, id: EffectId, section: Section) -> bool {
        self.unfolded.contains(&(id, section))
    }

    /// The row that folds `section`; folded, with what it is set to.
    fn section_row(
        &self,
        section: Section,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FieldRow {
        let id = effect.id;
        let open = self.is_unfolded(id, section);
        let kind = effect.kind.of();
        let told = (!open).then(|| self.section_text(section, at, effect, cx));
        let title = section.title();
        let label = div()
            .flex()
            .min_w_0()
            .items_baseline()
            .gap(space(2.0))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(div().flex_none().text_color(rgb(color::FG_2)).child(title.clone()))
            .children(told.map(|told| div().min_w_0().truncate().child(told)));
        let this = cx.entity().downgrade();
        let fold = move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            commit_typing(window, cx);
            let _ = this.update(cx, |this, cx| {
                if !this.unfolded.remove(&(id, section)) {
                    this.unfolded.insert((id, section));
                }
                cx.notify();
            });
        };
        let key = ElementId::Name(format!("effect-{}-{}", id.0, section.key()).into());
        let row = fold_row(key, title, label, open, fold, window, cx).w_full().h(space(7.0));
        // What an effect cue has moved in here.
        let moved = playing.filter(|_| !open).into_iter().flat_map(|playing| &playing.values);
        let moved = moved.filter(|moved| Section::of(kind, moved.value) == Some(section));
        let moved: Vec<_> = moved
            .map(|moved| {
                let name = div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND));
                let row = div().flex().items_center().gap(space(1.5)).pl(space(4.5));
                row.child(name.child(value_label(moved.value))).child(now_value(moved.value, moved.now))
            })
            .collect();
        let warned = (section == Section::SideChain).then(|| self.side_chain_warning(at, cx)).flatten();
        let warned = warned.map(|told| {
            let label = SharedString::from(told.clone());
            warning(told).id("side-chain-warning").role(Role::Label).aria_label(label).test_support()
        });
        let row = FieldRow::bare().field(section.key()).child(row);
        moved.into_iter().fold(row, FieldRow::child).children(warned)
    }

    /// What `section` is set to, in a line.
    fn section_text(&self, section: Section, at: usize, effect: &Effect, cx: &App) -> String {
        let kind = effect.kind.of();
        let values = effect.kind.values().into_iter().map(|(value, _)| value);
        let values = values.filter(|value| Section::of(kind, *value) == Some(section));
        let read = |value: EffectValue| {
            let now = self.shared(at, |effect| effect.kind.value(value)).shown().flatten();
            // A cut that is off is not worth its place.
            let is_off = now.is_some_and(|now| value.is_off_at(now));
            let told = now.map_or_else(|| t!("field.mixed"), |now| value_text(value, now));
            (!is_off).then(|| format!("{} {told}", value_label(value)))
        };
        let source = (section == Section::SideChain).then(|| self.source_name(at, cx));
        source.into_iter().chain(values.filter_map(read)).collect::<Vec<_>>().join(", ")
    }

    /// The bus that all of the edited effects go by, or their own signal.
    fn source_name(&self, at: usize, cx: &App) -> String {
        let source = self.shared(at, |effect| effect.kind.side_chain().map(String::from));
        let show = self.store.read(cx).show.as_ref().map(|show| &show.view.show);
        match source.shown() {
            None => t!("field.mixed"),
            Some(None) => t!("effects.side_chain_own"),
            Some(Some(bus)) if bus == EffectKind::NO_BUS => t!("live_main.no_input"),
            Some(Some(bus)) => {
                let name = show.and_then(|show| Some(show.bus(&bus)?.name.clone()));
                name.unwrap_or_else(|| t!("control_main.deleted"))
            }
        }
    }

    /// What is wrong with the bus they go by, if anything.
    fn side_chain_warning(&self, at: usize, cx: &App) -> Option<String> {
        let source = self.shared(at, |effect| effect.kind.side_chain().map(String::from));
        let show = self.store.read(cx).show.as_ref().map(|show| &show.view.show);
        let bus = source.shown()??;
        if bus == EffectKind::NO_BUS {
            Some(t!("value.side_chain_none"))
        } else {
            let gone = show.is_some_and(|show| show.bus(&bus).is_none());
            gone.then(|| t!("value.side_chain_unknown"))
        }
    }

    /// What a compressor or gate goes by: its own signal, or one of the show's busses; one that is gone, or was never
    /// chosen, stays.
    fn side_chain_row(&self, at: usize, effect: &Effect, cx: &App) -> FieldRow {
        let source = self.shared(at, |effect| effect.kind.side_chain().map(String::from)).shown();
        let show = self.store.read(cx).show.as_ref().map(|show| &show.view.show);
        let busses = show.map(|show| &show.busses[..]).unwrap_or_default();
        let own = Choice::new(None, t!("effects.side_chain_own"));
        let busses = busses.iter().map(|bus| Choice::new(Some(bus.id.clone()), bus.name.clone()));
        let choices: Vec<Choice<Option<String>>> = std::iter::once(own).chain(busses).collect();
        let write = self.writer(at, effect.kind.of());
        let choose = move |bus: Option<String>, _: &mut Window, cx: &mut App| {
            write(Rc::new(move |kind| kind.set_side_chain(bus.clone())), false, cx);
        };
        let select = select_or(
            ElementId::Name(format!("effect-{}-side-chain", effect.id.0).into()),
            with_missing(choices, source.as_ref(), self.source_name(at, cx)),
            source.as_ref(),
            t!("field.mixed").into(),
            self.locked(),
            t!("effects.side_chain_name"),
            choose,
        );
        FieldRow::new(t!("effects.side_chain_source")).child(select)
    }

    /// "Tap": the time of the delay at `at` from the beat it is pressed in; large, as it is hit in time and on touch
    /// screens. It counts as it is pressed, not as it is let go.
    pub(super) fn tap_button(&self, at: usize, effect: &Effect, cx: &mut Context<Self>) -> Button {
        let id = effect.id;
        let (pressed, by_keys) = (cx.entity().downgrade(), cx.entity().downgrade());
        let button =
            outline("effect-tap", !self.locked()).small(t!("effects.tap")).w_full().h(space(10.0)).on_click(
                move |e, window, cx| {
                    if by_key(e) {
                        commit_typing(window, cx);
                        let _ = by_keys.update(cx, |this, cx| this.tapped(at, id, cx));
                    }
                },
            );
        if self.locked() {
            return button;
        }
        button.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            commit_typing(window, cx);
            let _ = pressed.update(cx, |this, cx| this.tapped(at, id, cx));
        })
    }

    fn tapped(&mut self, at: usize, id: EffectId, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let own = self.taps.entry(id).or_default();
        if own.taps.is_over(now) {
            own.run = new_step_run(cx);
        }
        let (beat, run) = (own.taps.tap(now), own.run);
        let Some(beat) = beat else { return };
        // As fine as the field shows it.
        let time = (beat * 1000.0).round() / 1000.0;
        let change = move |chain: &mut jq_show::Chain| {
            if let Some(effect) = chain.get_mut(at) {
                effect.kind.set_value(EffectValue::Time, time);
            }
        };
        let change: Change = Rc::new(change);
        let write = self.edited.as_ref().filter(|_| !self.locked()).map(|edited| edited.write.clone());
        if let Some(write) = write {
            in_step_run(Some(run), cx, |cx: &mut Context<Self>| write(change, false, cx));
        }
        cx.notify();
    }
}
