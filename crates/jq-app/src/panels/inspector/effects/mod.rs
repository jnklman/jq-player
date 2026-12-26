//! The effects of the edited cues or of a bus: the chain from top to bottom, each effect a block that folds open, with
//! a switch, a handle to drag it to another place (Alt+Up and Alt+Down do the same), a button that sets it back to its
//! defaults (those of the preset it is from, if any) and one that removes it; above those from a library preset a line about
//! it ([`presets`]); below them "+ Effect" with the kinds and ready-made chains, and what is worth knowing of the whole.
//!
//! The view knows neither cues nor busses: it is given their chains and a way to write into them ([`Chains`]). Effects
//! are told apart by their id on the screen, and by their place when writing, as several cues have ids of their own.
//! Several cues can be edited together if their chains hold the same kinds in the same order ([`chain::alike`]);
//! otherwise they can only all be given the same chain.
//!
//! Of the state an effect cue holds ([`State`]) each effect has a switch more, before its own: whether the cue includes
//! it. One that is left alone is dimmed and stays folded.

mod bands;
pub(super) mod fields;
mod menus;
mod presets;
mod reorder;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, KeyDownEvent, MouseButton, MouseDownEvent, Role,
    SharedString, TestSupportExt, Window, canvas, div, px, rgb,
};
use jq_core::{EffectState, MeterOf};
use jq_show::{
    Chain, CueId, Effect, EffectId, EffectKind, EffectRef, EffectType, EffectValue, MAX_EFFECTS, Stereo,
    StereoSource,
};

use super::edit::Shared;
use super::rows::{FieldGroup, FieldRow, Rows};
use crate::assets::Icon;
use crate::control::effect_name;
use crate::effects::chain::{self, alike, boosts, summary, tail_secs};
use crate::effects::drive_plot::{DrivePlot, DriveShown};
use crate::effects::dynamics_plot::{DynamicsPlot, DynamicsShown, WriteLine, line_value};
use crate::effects::eq_plot::EqPlot;
use crate::effects::stereo_plot::{StereoPlot, StereoShown};
use crate::effects::time_plot::{TimePlot, TimeShown, has_time};
use crate::effects::values::{default_value, source_label, value_label};
use crate::format::secs;
use crate::i18n::t;
use crate::meters::watch_displays;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Choice, Tip, TipExt, commit_typing, focus_handle, focus_outline, focus_visible, fold_row, ghost,
    ghost_with, hint, icon, select_or, switch, warning, with_missing,
};
use fields::{ValueControl, now_line, now_value};
use presets::settings_of_new;
use reorder::{Blocks, Reorder};

/// A change to a chain; made to each of several.
pub(super) type Change = Rc<dyn Fn(&mut Chain)>;

/// A change to the settings of one effect.
type ChangeKind = Rc<dyn Fn(&mut EffectKind)>;

/// Writes a change into the edited chains; the flag says that a value is still being dragged. It may not reach back
/// into the view.
pub(super) type Write = Rc<dyn Fn(Change, bool, &mut App)>;

/// Includes an effect in an effect cue, or leaves it alone.
pub(super) type Include = Rc<dyn Fn(EffectId, bool, &mut App)>;

/// Gives an effect cue a chain in place of the one it holds.
pub(super) type Take = Rc<dyn Fn(Chain, &mut App)>;

/// Whose chains are edited.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Owner {
    Cue(CueId),
    /// Several, with their names.
    Cues(Vec<String>),
    Bus(String),
    /// The state of an effect cue, `on_bus`: for that of a bus. It is not played itself.
    State {
        cue: CueId,
        on_bus: bool,
    },
}

/// What there is to the state of an effect cue beside its chain.
#[derive(Clone)]
pub(super) struct State {
    /// The effects it leaves as they are in its targets.
    pub left_alone: Vec<EffectId>,
    pub include: Include,
    /// The chains of its targets that have effects, by name.
    pub sources: Vec<(String, Chain)>,
    /// Takes one of them over.
    pub take: Take,
    /// Said where it holds nothing.
    pub none: String,
}

/// What the view edits, as of now.
#[derive(Clone)]
pub(super) struct Chains {
    pub owner: Owner,
    /// As the fields show them: one, or one for each of several cues.
    pub chains: Vec<Chain>,
    pub write: Write,
    /// Things to say below the chain ([`chain_notes`]).
    pub notes: Vec<String>,
    pub state: Option<State>,
}

/// What is to be said of a chain of cues or of a bus, where it matters: `normalized` cues play at a level worked out
/// from the file, `bus_effects` says that a bus they go to has effects.
pub(super) fn chain_notes(chains: &[Chain], normalized: bool, bus_effects: bool) -> Vec<String> {
    let mut notes = Vec::new();
    if normalized && chains.iter().any(|chain| boosts(chain)) {
        notes.push(t!("effects.note_level"));
    }
    if bus_effects {
        notes.push(t!("effects.note_preview"));
    }
    notes
}

/// The heading of a group of values.
fn heading(told: String) -> FieldRow {
    FieldRow::bare().child(hint(told).pt(space(1.5)))
}

/// The groups in which the values of an effect stand: the first value of each, and its heading.
fn groups(kind: EffectType) -> Vec<(EffectValue, String)> {
    let mix = (EffectValue::Dry, t!("effects.group.mix"));
    match kind {
        // The room itself, what is heard of it, and how loud.
        EffectType::Reverb => vec![
            (EffectValue::Decay, t!("effects.group.room")),
            (EffectValue::LowCut, t!("effects.group.filter")),
            mix,
        ],
        // What it goes by, which is not heard.
        EffectType::Compressor | EffectType::Gate => {
            vec![(EffectValue::LowCut, t!("effects.group.side_chain")), mix]
        }
        _ => Vec::new(),
    }
}

/// `kind` with what an effect cue has made of it as it is now; `None` if it has changed nothing of it.
fn as_playing(kind: &EffectKind, playing: Option<&EffectState>) -> Option<EffectKind> {
    let playing = playing.filter(|playing| playing.kind.is_some() || !playing.values.is_empty())?;
    let mut kind = playing.kind.as_ref().unwrap_or(kind).clone();
    for moved in &playing.values {
        kind.set_value(moved.value, moved.now);
    }
    Some(kind)
}

pub(super) struct ChainView {
    store: Entity<Store>,
    edited: Option<Chains>,
    /// How the rows are drawn, from whoever draws the view.
    rows: Option<Rows>,
    /// The effects folded open.
    open: HashSet<EffectId>,
    /// The band selected in each equalizer, by its place; the first unless said otherwise.
    bands: HashMap<EffectId, usize>,
    plots: HashMap<EffectId, Entity<EqPlot>>,
    dynamics: HashMap<EffectId, Entity<DynamicsPlot>>,
    times: HashMap<EffectId, Entity<TimePlot>>,
    drives: HashMap<EffectId, Entity<DrivePlot>>,
    stereos: HashMap<EffectId, Entity<StereoPlot>>,
    blocks: Blocks,
    reorder: Option<Reorder>,
}

impl ChainView {
    pub(super) fn new(store: Entity<Store>) -> Self {
        Self {
            store,
            edited: None,
            rows: None,
            open: HashSet::new(),
            bands: HashMap::new(),
            plots: HashMap::new(),
            dynamics: HashMap::new(),
            times: HashMap::new(),
            drives: HashMap::new(),
            stereos: HashMap::new(),
            blocks: Blocks::default(),
            reorder: None,
        }
    }

    /// Set each time the panel around it is drawn. The first effect of a chain starts open, of an effect cue the first
    /// that it includes.
    pub(super) fn show(&mut self, edited: Chains, rows: Rows) {
        if self.edited.is_none()
            && let Some(first) = edited.chains.first().and_then(|chain| {
                let left_alone = edited.state.as_ref().map(|state| &state.left_alone[..]).unwrap_or_default();
                chain.iter().find(|effect| !left_alone.contains(&effect.id))
            })
        {
            self.open.insert(first.id);
        }
        let ids: HashSet<EffectId> =
            edited.chains.iter().flat_map(|chain| chain.iter()).map(|effect| effect.id).collect();
        self.plots.retain(|id, _| ids.contains(id));
        self.dynamics.retain(|id, _| ids.contains(id));
        self.times.retain(|id, _| ids.contains(id));
        self.drives.retain(|id, _| ids.contains(id));
        self.stereos.retain(|id, _| ids.contains(id));
        if rows.locked || self.reorder.as_ref().is_some_and(|_| edited.chains.len() != 1) {
            self.reorder = None;
        }
        (self.edited, self.rows) = (Some(edited), Some(rows));
    }

    /// The chain shown: of several, the first one, with the ids that tell its effects apart.
    fn chain(&self) -> &[Effect] {
        self.edited
            .as_ref()
            .and_then(|edited| edited.chains.first())
            .map(|chain| &chain[..])
            .unwrap_or_default()
    }

    fn locked(&self) -> bool {
        self.rows.as_ref().is_none_or(|rows| rows.locked)
    }

    fn several(&self) -> bool {
        self.edited.as_ref().is_some_and(|edited| edited.chains.len() > 1)
    }

    fn on_bus(&self) -> bool {
        self.edited
            .as_ref()
            .is_some_and(|edited| matches!(edited.owner, Owner::Bus(_) | Owner::State { on_bus: true, .. }))
    }

    fn state(&self) -> Option<&State> {
        self.edited.as_ref()?.state.as_ref()
    }

    /// Whether the effect cue changes the effect `id` of its state; elsewhere there is no question.
    fn includes(&self, id: EffectId) -> bool {
        self.state().is_none_or(|state| !state.left_alone.contains(&id))
    }

    /// Includes the effect `id` of an effect cue, which then opens, or leaves it alone.
    fn include(&mut self, id: EffectId, included: bool, cx: &mut Context<Self>) {
        let Some(include) = self.state().filter(|_| !self.locked()).map(|state| state.include.clone()) else {
            return;
        };
        include(id, included, cx);
        if included {
            self.open.insert(id);
        } else {
            self.open.remove(&id);
        }
        cx.notify();
    }

    /// Whether more effects fit, in every chain.
    fn fits(&self, more: usize) -> bool {
        self.edited.as_ref().is_some_and(|edited| edited.chains.iter().all(|own| chain::fits(own, more)))
    }

    fn write(&self, change: impl Fn(&mut Chain) + 'static, cx: &mut App) {
        if let Some(edited) = self.edited.as_ref().filter(|_| !self.locked()) {
            (edited.write.clone())(Rc::new(change), false, cx);
        }
    }

    /// Adds effects at the end; the first of them opens. Each of several cues gets them.
    fn add(&mut self, effects: Chain, cx: &mut Context<Self>) {
        if !self.fits(effects.len()) {
            return;
        }
        self.open.extend(effects.first().map(|effect| effect.id));
        self.write(move |chain| chain.append(effects.clone()), cx);
        cx.notify();
    }

    /// Puts `effects` in place of what is there.
    fn replace(&mut self, effects: Chain, cx: &mut Context<Self>) {
        self.open.extend(effects.first().map(|effect| effect.id));
        self.write(move |chain| chain.clone_from(&effects), cx);
        cx.notify();
    }

    fn move_to(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from != to && to < self.chain().len() {
            self.write(move |own| chain::move_effect(own, from, to), cx);
            cx.notify();
        }
    }

    /// What the owner's effects do now where that is not what is saved.
    fn playing(&self, cx: &App) -> Vec<EffectState> {
        let state = &self.store.read(cx).state;
        match self.edited.as_ref().map(|edited| &edited.owner) {
            Some(Owner::Cue(cue)) => state.active(*cue).map(|active| active.effects.clone()),
            Some(Owner::Bus(id)) => {
                let bus = state.busses.iter().find(|bus| bus.id == *id);
                bus.map(|bus| bus.effects.iter().filter(|effect| effect.differs).cloned().collect())
            }
            _ => None,
        }
        .unwrap_or_default()
    }

    /// What `read` finds in the effect at `at` of every chain.
    fn shared<T: PartialEq>(&self, at: usize, read: impl Fn(&Effect) -> T) -> Shared<T> {
        let chains = self.edited.iter().flat_map(|edited| &edited.chains);
        let mut found = chains.filter_map(|chain| chain.get(at)).map(read);
        match found.next() {
            Some(first) if found.all(|other| other == first) => Shared::Same(first),
            _ => Shared::Mixed,
        }
    }

    /// What the presets that the effects at `at` are from have for `value`, if all the same.
    fn preset_value(&self, at: usize, value: EffectValue) -> Option<f64> {
        let of = |chain: &Chain| chain.original(chain.get(at)?.id)?.kind.value(value);
        let mut found = self.edited.iter().flat_map(|edited| &edited.chains).map(of);
        let first = found.next()??;
        found.all(|other| other == Some(first)).then_some(first)
    }

    /// Writes into the settings of the effect at `at`, if it is of that kind (still).
    fn writer(&self, at: usize, kind: EffectType) -> impl Fn(ChangeKind, bool, &mut App) + use<> {
        let write = self.edited.as_ref().filter(|_| !self.locked()).map(|edited| edited.write.clone());
        move |change, live, cx| {
            let Some(write) = &write else { return };
            let change = move |chain: &mut Chain| {
                if let Some(effect) = chain.get_mut(at).filter(|effect| effect.kind.of() == kind) {
                    change(&mut effect.kind);
                }
            };
            write(Rc::new(change), live, cx);
        }
    }

    /// The row of a value of the effect at `at`.
    #[allow(clippy::too_many_arguments)]
    fn value_row(
        &self,
        at: usize,
        effect: &Effect,
        value: EffectValue,
        playing: Option<&EffectState>,
        window: &mut Window,
        cx: &mut App,
    ) -> FieldRow {
        let kind = effect.kind.of();
        let shape = match (&effect.kind, value.band()) {
            (EffectKind::Eq(eq), Some(band)) => eq.bands.get(band - 1).map(|band| band.shape),
            _ => None,
        };
        let label = value_label(value);
        let control = ValueControl {
            key: format!("effect-{}-{value:?}", effect.id.0),
            name: label.clone(),
            value,
            kind,
            now: match self.shared(at, |effect| effect.kind.value(value)) {
                Shared::Same(Some(now)) => Shared::Same(now),
                _ => Shared::Mixed,
            },
            reset: self
                .preset_value(at, value)
                .unwrap_or_else(|| default_value(kind, self.on_bus(), value, shape)),
            several: self.several(),
            locked: self.locked(),
        };
        let write = self.writer(at, kind);
        let write = move |to: f64, live: bool, cx: &mut App| {
            write(Rc::new(move |kind| _ = kind.set_value(value, to)), live, cx);
        };
        let control = control.draw(Rc::new(write), window, cx);
        let now = playing.and_then(|playing| playing.values.iter().find(|moved| moved.value == value));
        let now = now.map(|moved| now_value(value, moved.now));
        FieldRow::new(label).child(control).children(now)
    }

    /// A choice of the effect at `at` that is on or off, found by `of`; `key` tells it from its others.
    #[allow(clippy::too_many_arguments)]
    fn choice_switch(
        &self,
        at: usize,
        effect: &Effect,
        key: &str,
        label: String,
        of: fn(&mut EffectKind) -> Option<&mut bool>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let on = self.shared(at, |effect| of(&mut effect.kind.clone()).is_some_and(|on| *on));
        let mixed = on.is_mixed().then(|| hint(format!("({})", t!("field.mixed"))));
        let write = self.writer(at, effect.kind.of());
        let toggle = move |next: bool, _: &mut Window, cx: &mut App| {
            let change = move |kind: &mut EffectKind| {
                if let Some(on) = of(kind) {
                    *on = next;
                }
            };
            write(Rc::new(change), false, cx);
        };
        let id = format!("effect-{}-{key}", effect.id.0);
        let control = switch(id, on == Shared::Same(true), false, label.into(), toggle, window, cx)
            .disabled(self.locked());
        div().flex().min_h(space(8.0)).items_center().gap(space(2.0)).child(control).children(mixed)
    }

    /// The echoes from side to side.
    fn ping_pong_row(&self, at: usize, effect: &Effect, window: &mut Window, cx: &mut App) -> FieldRow {
        fn of(kind: &mut EffectKind) -> Option<&mut bool> {
            if let EffectKind::Delay(delay) = kind { Some(&mut delay.ping_pong) } else { None }
        }
        let label = t!("effects.ping_pong");
        FieldRow::new(label.clone()).child(self.choice_switch(at, effect, "ping-pong", label, of, window, cx))
    }

    /// What a stereo does with the sides before its width: which are heard, whether they are swapped, and their polarity.
    fn stereo_rows(&self, at: usize, effect: &Effect, window: &mut Window, cx: &mut App) -> [FieldRow; 3] {
        fn of(kind: &mut EffectKind) -> Option<&mut Stereo> {
            if let EffectKind::Stereo(stereo) = kind { Some(stereo) } else { None }
        }
        fn swap(kind: &mut EffectKind) -> Option<&mut bool> {
            Some(&mut of(kind)?.swap)
        }
        fn left(kind: &mut EffectKind) -> Option<&mut bool> {
            Some(&mut of(kind)?.invert_left)
        }
        fn right(kind: &mut EffectKind) -> Option<&mut bool> {
            Some(&mut of(kind)?.invert_right)
        }
        let source = self.shared(at, |effect| of(&mut effect.kind.clone()).map(|own| own.source));
        let write = self.writer(at, EffectType::Stereo);
        let choose = move |source: StereoSource, _: &mut Window, cx: &mut App| {
            let change = move |kind: &mut EffectKind| {
                if let Some(own) = of(kind) {
                    own.source = source;
                }
            };
            write(Rc::new(change), false, cx);
        };
        let label = SharedString::from(t!("effects.source"));
        let source = select_or(
            ElementId::Name(format!("effect-{}-source", effect.id.0).into()),
            StereoSource::ALL.map(|source| Choice::new(source, source_label(source))).into(),
            source.shown().flatten().as_ref(),
            t!("field.mixed").into(),
            self.locked(),
            label.clone(),
            choose,
        );
        let name = t!("effects.swap");
        let swapped = self.choice_switch(at, effect, "swap", name.clone(), swap, window, cx);
        // Side by side, as on a desk.
        let label_left = t!("effects.invert_left");
        let label_right = t!("effects.invert_right");
        let left = self.choice_switch(at, effect, "invert-left", label_left, left, window, cx);
        let right = self.choice_switch(at, effect, "invert-right", label_right, right, window, cx);
        let sides = [left.child(t!("effects.left")), right.child(t!("effects.right"))];
        [
            FieldRow::new(label).child(source),
            FieldRow::new(name).child(swapped),
            FieldRow::new(t!("effects.polarity"))
                .child(div().flex().gap(space(6.0)).text(text::SM).children(sides)),
        ]
    }

    /// What a compressor or gate goes by: its own signal, or one of the show's busses; one that is gone, or was never chosen,
    /// stays and says so.
    fn side_chain_row(&self, at: usize, effect: &Effect, cx: &App) -> FieldRow {
        let source = self.shared(at, |effect| effect.kind.side_chain().map(String::from));
        let show = self.store.read(cx).show.as_ref().map(|show| &show.view.show);
        let busses = show.map(|show| &show.busses[..]).unwrap_or_default();
        let own = Choice::new(None, t!("effects.side_chain_own"));
        let busses = busses.iter().map(|bus| Choice::new(Some(bus.id.clone()), bus.name.clone()));
        let choices: Vec<Choice<Option<String>>> = std::iter::once(own).chain(busses).collect();
        let source = source.shown();
        let (gone, warned) = match &source {
            Some(Some(bus)) if bus == EffectKind::NO_BUS => {
                (t!("live_main.no_input"), Some(t!("value.side_chain_none")))
            }
            Some(Some(bus)) if show.is_some_and(|show| show.bus(bus).is_none()) => {
                (t!("control_main.deleted"), Some(t!("value.side_chain_unknown")))
            }
            _ => (String::new(), None),
        };
        let write = self.writer(at, effect.kind.of());
        let choose = move |bus: Option<String>, _: &mut Window, cx: &mut App| {
            write(Rc::new(move |kind| kind.set_side_chain(bus.clone())), false, cx);
        };
        let select = select_or(
            ElementId::Name(format!("effect-{}-side-chain", effect.id.0).into()),
            with_missing(choices, source.as_ref(), gone),
            source.as_ref(),
            t!("field.mixed").into(),
            self.locked(),
            t!("effects.side_chain_name"),
            choose,
        );
        let warned = warned.map(|told| {
            let label = SharedString::from(told.clone());
            warning(told).id("side-chain-warning").role(Role::Label).aria_label(label).test_support()
        });
        FieldRow::new(t!("effects.side_chain_source")).child(select).children(warned)
    }

    /// What names the effect to what listens to it; `None` for several cues, of which none is the one to be shown.
    fn heard_of(&self, id: EffectId) -> Option<MeterOf> {
        match &self.edited.as_ref()?.owner {
            Owner::Cue(cue) => Some(MeterOf::CueEffect(*cue, id)),
            Owner::Bus(bus) => Some(MeterOf::BusEffect(bus.clone(), id)),
            Owner::Cues(_) | Owner::State { .. } => None,
        }
    }

    /// The effects whose displays are open.
    fn looked_at(&self, cx: &App) -> Vec<MeterOf> {
        let spectrum = self.store.read(cx).layout.spectrum.any();
        let open = self.chain().iter().filter(|effect| self.open.contains(&effect.id));
        let drawn = open.filter(|effect| spectrum || effect.kind.of() != EffectType::Eq);
        drawn.filter_map(|effect| self.heard_of(effect.id)).collect()
    }

    /// The picture of what a compressor, limiter or gate does; none of several cues whose settings differ.
    fn dynamics_plot(
        &mut self,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        line_value(&effect.kind)?;
        if self.shared(at, |effect| effect.kind.clone()).is_mixed() {
            return None;
        }
        let now = as_playing(&effect.kind, playing);
        let key = now.as_ref().unwrap_or(&effect.kind).side_chain();
        let key = key.filter(|_| !playing.map_or(effect.off, |playing| playing.off)).map(|bus| {
            let show = self.store.read(cx).show.as_ref();
            show.and_then(|show| Some(show.view.show.bus(bus)?.name.clone())).unwrap_or_default()
        });
        let shown = DynamicsShown {
            kind: effect.kind.clone(),
            now,
            key,
            off: effect.off,
            locked: self.locked(),
            of: self.heard_of(effect.id),
        };
        let (write, several) = (self.writer(at, effect.kind.of()), self.several());
        let write: WriteLine = Rc::new(move |value, to, live, cx| {
            // Several cues are written only where the pull ends.
            if !(live && several) {
                write(Rc::new(move |kind| _ = kind.set_value(value, to)), live, cx);
            }
        });
        let made = (shown.clone(), write.clone());
        let plot = self.dynamics.entry(effect.id);
        let plot = plot.or_insert_with(|| cx.new(|cx| DynamicsPlot::new(made.0, made.1, cx))).clone();
        plot.update(cx, |plot, cx| plot.show(shown, write, cx));
        Some(div().py(space(2.0)).child(plot).into_any_element())
    }

    /// The picture of the echoes of a delay or of a reverb's room; none of several cues whose settings differ.
    fn time_plot(
        &mut self,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !has_time(&effect.kind) || self.shared(at, |effect| effect.kind.clone()).is_mixed() {
            return None;
        }
        let shown = TimeShown {
            kind: effect.kind.clone(),
            now: as_playing(&effect.kind, playing),
            off: effect.off,
            of: self.heard_of(effect.id),
        };
        let made = shown.clone();
        let plot = self.times.entry(effect.id).or_insert_with(|| cx.new(|cx| TimePlot::new(made, cx)));
        plot.update(cx, |plot, cx| plot.show(shown, cx));
        Some(div().py(space(2.0)).child(plot.clone()).into_any_element())
    }

    /// The picture of the drive of a Lo-fi; none of several cues whose settings differ.
    fn drive_plot(
        &mut self,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let EffectKind::Lofi(lofi) = &effect.kind else { return None };
        if self.shared(at, |effect| effect.kind.clone()).is_mixed() {
            return None;
        }
        let now = as_playing(&effect.kind, playing);
        let shown = DriveShown { lofi: *lofi, now, off: effect.off, of: self.heard_of(effect.id) };
        let made = shown.clone();
        let plot = self.drives.entry(effect.id).or_insert_with(|| cx.new(|cx| DrivePlot::new(made, cx)));
        plot.update(cx, |plot, cx| plot.show(shown, cx));
        Some(div().py(space(2.0)).child(plot.clone()).into_any_element())
    }

    /// The goniometer and the correlation of what comes out of a stereo; only of what can be heard.
    fn stereo_plot(&mut self, effect: &Effect, cx: &mut Context<Self>) -> Option<AnyElement> {
        if effect.kind.of() != EffectType::Stereo {
            return None;
        }
        let shown = StereoShown { off: effect.off, of: self.heard_of(effect.id)? };
        let made = shown.clone();
        let plot = self.stereos.entry(effect.id).or_insert_with(|| cx.new(|cx| StereoPlot::new(made, cx)));
        plot.update(cx, |plot, cx| plot.show(shown, cx));
        Some(div().py(space(2.0)).child(plot.clone()).into_any_element())
    }

    /// The rows of an effect folded open.
    fn body(
        &mut self,
        at: usize,
        effect: &Effect,
        playing: Option<&EffectState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = self.rows.clone()?;
        let (fields, plot) = match &effect.kind {
            EffectKind::Eq(eq) => {
                let (mut fields, plot) = self.bands(at, effect, eq, playing, window, cx);
                // Not of the band above them.
                fields.push(heading(t!("effects.all_bands")));
                let levels = [EffectValue::Dry, EffectValue::Wet];
                fields.extend(levels.map(|value| self.value_row(at, effect, value, playing, window, cx)));
                (fields, plot)
            }
            kind => {
                let values = kind.values();
                let fields = values.into_iter().map(|(value, _)| {
                    let row = self.value_row(at, effect, value, playing, window, cx);
                    (value, row)
                });
                let mut fields: Vec<_> = fields.collect();
                if effect.kind.of().has_side_chain() {
                    let cut = fields.iter().position(|(value, _)| *value == EffectValue::LowCut);
                    let row = self.side_chain_row(at, effect, cx);
                    fields.insert(cut.unwrap_or(fields.len()), (EffectValue::LowCut, row));
                }
                for (first, title) in groups(effect.kind.of()) {
                    if let Some(at) = fields.iter().position(|(value, _)| *value == first) {
                        fields.insert(at, (first, heading(title)));
                    }
                }
                // Between how the echoes sound and how loud they are.
                if effect.kind.of() == EffectType::Delay {
                    let row = self.ping_pong_row(at, effect, window, cx);
                    let dry = fields.iter().position(|(value, _)| *value == EffectValue::Dry);
                    fields.insert(dry.unwrap_or(fields.len()), (EffectValue::Dry, row));
                }
                if effect.kind.of() == EffectType::Stereo {
                    let rows = self.stereo_rows(at, effect, window, cx);
                    fields.splice(0..0, rows.map(|row| (EffectValue::Width, row)));
                }
                let dynamics = self.dynamics_plot(at, effect, playing, cx);
                let time = dynamics.or_else(|| self.time_plot(at, effect, playing, cx));
                let plot = time.or_else(|| self.drive_plot(at, effect, playing, cx));
                let plot = plot.or_else(|| self.stereo_plot(effect, cx));
                (fields.into_iter().map(|(_, row)| row).collect(), plot)
            }
        };
        let count = fields.len();
        let fields =
            fields.into_iter().enumerate().map(|(i, row)| row.render(i + 1 == count, None, &rows, cx));
        let fields: Vec<_> = fields.collect();
        Some(
            div()
                .flex()
                .flex_col()
                .px(space(3.0))
                .pb(space(1.0))
                .border_t_1()
                .border_color(rgb(color::LINE))
                .children(plot)
                .children(fields)
                .into_any_element(),
        )
    }

    /// The effect at `at`: its head and, folded open, its fields.
    fn block(
        &mut self,
        at: usize,
        effect: &Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, key) = (effect.id, effect.id.0);
        let (locked, count) = (self.locked(), self.chain().len());
        let kind = effect.kind.of();
        let name = EffectRef::of(self.chain(), id).map(effect_name).unwrap_or_default();
        let off = self.shared(at, |effect| effect.off);
        let on = off != Shared::Same(true);
        let included = self.includes(id);
        let open = included && self.open.contains(&id);
        let playing = self.playing(cx).into_iter().find(|playing| playing.id == id);
        let this = cx.entity().downgrade();

        let power = ghost_with(
            "effect-power",
            !locked && included,
            if on && included { color::GO } else { color::DIM },
        )
        .with_icon(Icon::Power, 16.0, t!("effects.on", effect = &name))
        .toggled(on)
        .with_tip(Tip::new(if on { t!("effects.turn_off") } else { t!("effects.turn_on") }))
        .on_click(cx.listener(move |this, _, window, cx| {
            commit_typing(window, cx);
            let change = move |chain: &mut Chain| {
                if let Some(effect) = chain.get_mut(at) {
                    effect.off = on;
                }
            };
            this.write(change, cx);
        }));
        let include = self.state().is_some().then(|| {
            let tip = if included { t!("effect_state.included") } else { t!("effect_state.left_alone") };
            let this = this.clone();
            let toggle = move |included: bool, window: &mut Window, cx: &mut App| {
                commit_typing(window, cx);
                let _ = this.update(cx, |this, cx| this.include(id, included, cx));
            };
            let label = t!("effect_state.include", effect = &name).into();
            let switch = switch(format!("effect-{key}-include"), included, false, label, toggle, window, cx);
            div()
                .id("effect-include")
                .flex()
                .flex_none()
                .px(space(1.0))
                .child(switch.disabled(locked))
                .with_tip(Tip::new(tip))
        });
        let told = if !included {
            t!("effect.unchanged")
        } else if off.is_mixed() {
            t!("field.mixed")
        } else {
            summary(&effect.kind)
        };
        let several = self.several();
        let label = || {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(space(2.0))
                .text(text::arbitrary(13.0))
                .text_color(rgb(if on && included { color::FG } else { color::MUTED_FOREGROUND }))
                .child(div().flex_none().child(name.clone()))
                .children((!several).then(|| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(told.clone())
                }))
        };
        let focus = focus_handle(format!("effect-{key}-fold"), window, cx);
        let ring = focus_visible(&focus, window, cx);
        // A click takes the focus, so that Alt+Up and Alt+Down move this effect.
        let pressed = focus.clone();
        let fold = move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            commit_typing(window, cx);
            pressed.focus(window, cx);
            let _ = this.update(cx, |this, cx| {
                if !this.open.remove(&id) {
                    this.open.insert(id);
                }
                cx.notify();
            });
        };
        let fold = included.then(|| {
            let id = ElementId::Name(format!("effect-{key}-fold").into());
            fold_row(id, name.clone(), label(), open, fold, window, cx)
                .track_focus(&focus)
                .relative()
                .flex_1()
                .min_w_0()
                .h(space(9.0))
                .rounded(radius::MD)
                .when(ring, |this| this.child(focus_outline(radius::MD, -2.0)))
        });
        // What is left alone has nothing to unfold.
        let folded = (!included).then(|| {
            let row = div().flex().flex_1().min_w_0().h(space(9.0)).items_center();
            row.pl(space(5.0)).opacity(0.7).child(label())
        });
        let handle = (!locked && count > 1).then(|| {
            div()
                .id("effect-handle")
                .flex()
                .flex_none()
                .text_color(rgb(color::DIM))
                .cursor_grab()
                .touch_drag()
                .hover(|style| style.text_color(rgb(color::FG_2)))
                .child(icon(Icon::DotsSixVertical, px(16.8)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        commit_typing(window, cx);
                        window.prevent_default();
                        this.reorder = Some(Reorder::new(at, e.position.y));
                        cx.notify();
                    }),
                )
                .with_tip(Tip::new(t!("effects.drag")))
                .test_support()
        });
        // As it is in its preset, or when newly added here; it keeps its place and its switch.
        let on_bus = self.on_bus();
        let mut chains = self.edited.iter().flat_map(|edited| &edited.chains);
        let differs = chains.clone().any(|chain| {
            let own = chain.get(at).map(|effect| &effect.kind);
            own != settings_of_new(chain, at, on_bus).as_ref()
        });
        let of_preset =
            chains.all(|chain| chain.get(at).is_some_and(|effect| chain.original(effect.id).is_some()));
        let tip = if of_preset { t!("effects.reset_tip_preset") } else { t!("effects.reset_tip") };
        let reset = ghost("effect-reset", !locked && included && differs)
            .with_icon(Icon::ArrowCounterClockwise, 16.0, t!("effects.reset", effect = &name))
            .with_tip(Tip::new(tip))
            .on_click(cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                let change = move |chain: &mut Chain| {
                    if let Some(settings) = settings_of_new(chain, at, on_bus)
                        && chain[at].kind.of() == kind
                    {
                        chain[at].kind = settings;
                    }
                };
                this.write(change, cx);
            }));
        let remove = ghost("effect-remove", !locked)
            .with_icon(Icon::Trash, 16.0, t!("effects.remove", effect = &name))
            .with_tip(Tip::new(t!("effects.remove", effect = &name)))
            .on_click(cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                let change = move |chain: &mut Chain| {
                    if at < chain.len() && chain[at].kind.of() == kind {
                        chain.remove(at);
                    }
                };
                this.write(change, cx);
            }));
        // Switched otherwise than saved, by the operator or an effect cue.
        let switched = playing.as_ref().filter(|playing| playing.off != effect.off).map(|playing| {
            let now = if playing.off { t!("effects.is_off") } else { t!("effects.is_on") };
            div().flex_none().child(now_line("effect-now-on".to_owned(), now))
        });
        let head = div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .px(space(2.0))
            .children(handle)
            .children(include)
            .child(power)
            .children(fold)
            .children(folded)
            .children(switched)
            .child(reset)
            .child(remove);
        let body = if open { self.body(at, effect, playing.as_ref(), window, cx) } else { None };
        let blocks = self.blocks.clone();
        let place = canvas(
            move |bounds, _, _| {
                let mut blocks = blocks.borrow_mut();
                blocks.resize(count, Default::default());
                blocks[at] = bounds;
            },
            |_, _, _, _| {},
        );
        let moving = self.reorder.as_ref().and_then(Reorder::moving) == Some(at);
        div()
            .id(ElementId::Name(format!("effect-{key}").into()))
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(name))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let modifiers = &e.keystroke.modifiers;
                if !modifiers.alt || modifiers.control || modifiers.shift || modifiers.platform {
                    return;
                }
                let to = match e.keystroke.key.as_str() {
                    "up" => at.checked_sub(1),
                    "down" => Some(at + 1),
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(to) = to.filter(|_| !this.locked()) {
                    this.move_to(at, to, cx);
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL_2))
            .when(moving, |this| this.opacity(0.5))
            .child(place.absolute().inset_0())
            .child(head)
            .children(body)
            .test_support()
            .into_any_element()
    }

    /// How long the chain rings on, what an effect cue has added to it as it plays, and the notes.
    fn below(&self, cx: &App) -> Vec<AnyElement> {
        let Some(edited) = &self.edited else { return Vec::new() };
        let mut told = Vec::new();
        if let [chain] = edited.chains.as_slice()
            && !chain.is_empty()
            && edited.state.is_none()
        {
            let tail = tail_secs(chain);
            told.push(match (tail > 0.05, self.on_bus()) {
                (false, _) => t!("effects.no_tail"),
                (true, false) => t!("effects.tail", time = secs(tail)),
                (true, true) => t!("effects.tail_bus", time = secs(tail)),
            });
        }
        let added: Vec<_> = self.playing(cx).iter().filter_map(|playing| playing.added).collect();
        if !added.is_empty() {
            let added = added.into_iter().map(effect_name).collect::<Vec<_>>().join(", ");
            told.push(t!("effects.added", effects = added));
        }
        told.extend(edited.notes.iter().cloned());
        let line = |(i, told): (usize, String)| {
            let id = ElementId::NamedInteger("effects-note".into(), i as u64);
            let name = SharedString::from(told.clone());
            hint(told).id(id).role(gpui_kit::Role::Label).aria_label(name).test_support().into_any_element()
        };
        told.into_iter().enumerate().map(line).collect()
    }
}

impl Render for ChainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((edited, rows)) = self.edited.clone().zip(self.rows.clone()) else { return div() };
        watch_displays(self.looked_at(cx), &self.store, window, cx);
        let chain = self.chain().to_vec();
        let same = alike(&edited.chains);
        let count = match (same, chain.len()) {
            (true, 1..) => t!("effects.count", count = chain.len(), max = MAX_EFFECTS),
            _ => String::new(),
        };
        let title = FieldGroup::new(t!("inspector.tab.effects")).aside(count).aside(self.chain_menu(cx));
        let title = title.render(true, &rows, cx);
        let content = div().flex().flex_col().gap(space(2.0)).pt(space(2.0));
        let content = if !same {
            content.child(self.unlike(&edited, cx))
        } else {
            let mut blocks: Vec<AnyElement> = Vec::new();
            for (at, effect) in chain.iter().enumerate() {
                blocks.extend(self.preset_lines(at, cx));
                blocks.push(self.block(at, effect, window, cx));
            }
            let none = chain.is_empty().then(|| {
                let none = match (&edited.owner, &edited.state) {
                    (_, Some(state)) => state.none.clone(),
                    (Owner::Cues(_), _) => t!("effects.none_cues"),
                    (Owner::Bus(_), _) => t!("effects.none_bus"),
                    _ => t!("effects.none"),
                };
                hint(none.clone())
                    .id("effects-none")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(none))
                    .test_support()
            });
            content
                .children(none)
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(space(1.5))
                        .children(blocks)
                        .children(self.reorder_line()),
                )
                .child(self.add_menu(cx))
                .children(self.below(cx))
        };
        div().flex().flex_col().child(title).child(content).children(self.reorder_listeners(cx))
    }
}
