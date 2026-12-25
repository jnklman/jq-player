//! The fields for how a show behaves ([`ShowPreset`]): its exclusive mode, how cue numbers read, the
//! level limits and normalization. The show menu changes the open show with them, the new show dialog what the next one
//! starts with; what a change does is the owner's ([`SettingsOwner`]).

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, Subscription, WeakEntity, Window, div, font, px, rgb,
};
use jq_show::{Exclusive, FadeCurve, LevelLimits, Numbering, OthersEffect, OthersScope, ShowPreset};

use crate::curve::Way;
use crate::curve::button::{CurveHooks, CurveSpec, curve_button};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, font as fonts, space, text};
use crate::widgets::{
    Choice, NumberEvent, NumberField, NumberSpec, checkbox, field, hint, select, switch, tracked,
};

/// A view with these fields.
pub trait SettingsOwner: Sized + 'static {
    /// The settings as they are now; `None` without a show.
    fn settings(&self, cx: &App) -> Option<ShowPreset>;

    /// One of them was changed.
    fn change(&mut self, change: Change, cx: &mut Context<Self>);
}

/// What was changed, with its new value.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Exclusive(Exclusive),
    Numbering(Numbering),
    Limits(LevelLimits),
    Normalization { target: f64, on_import: bool },
}

impl Change {
    /// Makes it in `settings`.
    pub fn apply(self, settings: &mut ShowPreset) {
        match self {
            Self::Exclusive(exclusive) => settings.exclusive = exclusive,
            Self::Numbering(numbering) => settings.numbering = numbering,
            Self::Limits(limits) => settings.level_limits = limits,
            Self::Normalization { target, on_import } => {
                (settings.loudness_target, settings.normalize_on_import) = (target, on_import);
            }
        }
    }
}

/// Which number field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    Fade,
    MinDb,
    MaxDb,
    Target,
}

impl Number {
    const ALL: [Self; 4] = [Self::Fade, Self::MinDb, Self::MaxDb, Self::Target];

    fn label(self) -> String {
        match self {
            Self::Fade => t!("showmenu.fade_secs"),
            Self::MinDb => t!("showmenu.min_db"),
            Self::MaxDb => t!("showmenu.max_db"),
            Self::Target => t!("showmenu.target_loudness"),
        }
    }

    fn spec(self) -> NumberSpec {
        let (range, step) = match self {
            Self::Fade => (OthersEffect::FADE_RANGE, 0.5),
            Self::MinDb | Self::MaxDb => (LevelLimits::RANGE, 1.0),
            Self::Target => (ShowPreset::LOUDNESS_TARGETS, 1.0),
        };
        let (min, max) = range.into_inner();
        NumberSpec { min: Some(min), max: Some(max), step, ..NumberSpec::default() }
    }

    fn value(self, settings: &ShowPreset) -> f64 {
        match self {
            Self::Fade => settings.exclusive.fade,
            Self::MinDb => settings.level_limits.min_db,
            Self::MaxDb => settings.level_limits.max_db,
            Self::Target => settings.loudness_target,
        }
    }

    fn change(self, value: f64, settings: ShowPreset) -> Change {
        let (exclusive, limits) = (settings.exclusive, settings.level_limits);
        match self {
            Self::Fade => Change::Exclusive(Exclusive { fade: value, ..exclusive }),
            Self::MinDb => Change::Limits(LevelLimits { min_db: value, ..limits }),
            Self::MaxDb => Change::Limits(LevelLimits { max_db: value, ..limits }),
            Self::Target => Change::Normalization { target: value, on_import: settings.normalize_on_import },
        }
    }
}

/// The number fields, kept by the owner; the rest is drawn from the settings. Every section is a [`section`] under its
/// [`heading`], with `lock` (what keeps it from being changed) in the heading.
pub struct SettingsFields {
    numbers: Vec<(Number, Entity<NumberField>)>,
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsFields {
    pub fn new<V: SettingsOwner>(store: Entity<Store>, window: &mut Window, cx: &mut Context<V>) -> Self {
        let mut subscriptions = Vec::new();
        let numbers = Number::ALL
            .into_iter()
            .map(|which| {
                let field = cx.new(|cx| NumberField::new(which.label(), which.spec(), window, cx));
                subscriptions.push(cx.subscribe(&field, move |this: &mut V, _, event: &NumberEvent, cx| {
                    if let NumberEvent::Changed(Some(value)) = *event {
                        edit(this, |settings| which.change(value, settings), cx);
                    }
                }));
                (which, field)
            })
            .collect();
        Self { numbers, store, _subscriptions: subscriptions }
    }

    /// Puts the numbers of `settings` into their fields; call it before drawing the sections.
    pub fn show(&self, settings: &ShowPreset, locked: bool, window: &mut Window, cx: &mut App) {
        for (which, field) in &self.numbers {
            let value = which.value(settings);
            field.update(cx, |field, cx| {
                field.set_name(which.label(), cx);
                field.show(Some(value), locked, window, cx);
            });
        }
    }

    /// A number with its label above.
    fn number(&self, which: Number) -> Div {
        let (_, input) = self.numbers.iter().find(|(number, _)| *number == which).expect("a field");
        field(which.label(), input.clone())
    }

    /// Exclusive mode, with its scope, fade and curve while it is on.
    pub fn cue_start<V: SettingsOwner>(
        &self,
        settings: &ShowPreset,
        locked: bool,
        lock: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Div {
        let exclusive = &settings.exclusive;
        let on = exclusive.on;
        let toggle = {
            let owner = cx.entity().downgrade();
            switch(
                "exclusive",
                on,
                false,
                t!("showmenu.exclusive").into(),
                move |on, _, cx| set_exclusive(&owner, on, cx),
                window,
                cx,
            )
            .disabled(locked)
        };
        let owner = cx.entity().downgrade();
        let row = div()
            .id("exclusive-row")
            .flex()
            .items_center()
            .gap(space(2.0))
            .text(text::SM)
            .text_color(rgb(color::FG_2))
            .when(!locked, |this| {
                this.cursor_pointer().on_click(move |_, _, cx| set_exclusive(&owner, !on, cx))
            })
            .child(toggle)
            .child(t!("showmenu.exclusive"));
        let section = section(2.5).child(heading(t!("showmenu.cue_start"), lock, window)).child(row);
        let section = if on { section.child(self.exclusive_fields(settings, locked, cx)) } else { section };
        section.child(hint(t!("showmenu.exclusive_hint")).mt(space(-1.0)))
    }

    /// The scope, fade and curve of exclusive mode.
    fn exclusive_fields<V: SettingsOwner>(
        &self,
        settings: &ShowPreset,
        locked: bool,
        cx: &mut Context<V>,
    ) -> Div {
        let exclusive = &settings.exclusive;
        let scopes = vec![
            Choice::new(OthersScope::All, t!("options.others_scope.all")),
            Choice::new(OthersScope::Bus, t!("options.others_scope.bus")),
        ];
        let set_scope = cx.entity().downgrade();
        let scope =
            select("scope", scopes, &exclusive.scope, locked, t!("showmenu.scope"), move |scope, _, cx| {
                edit_from(
                    &set_scope,
                    |settings| Change::Exclusive(Exclusive { scope, ..settings.exclusive }),
                    cx,
                );
            });
        let spec = CurveSpec {
            way: Way::Out,
            name: t!("curve.others").into(),
            secs: Some(exclusive.fade),
            floor_db: settings.level_limits.min_db,
            default: FadeCurve::FADE_OUT,
            compact: false,
        };
        let (writes, reads) = (cx.entity().downgrade(), cx.entity().downgrade());
        let hooks = CurveHooks::new(
            move |curve, cx| {
                edit_from(
                    &writes,
                    |settings| {
                        // None of its own for the one it has anyway.
                        let curve = (curve != FadeCurve::FADE_OUT).then_some(curve);
                        Change::Exclusive(Exclusive { curve, ..settings.exclusive })
                    },
                    cx,
                );
            },
            move |cx| Some(reads.upgrade()?.read(cx).settings(cx)?.exclusive.curve()),
        );
        let curve =
            curve_button("curve-show-others", spec, Some(exclusive.curve()), locked, hooks, &self.store);
        div()
            .grid()
            .grid_cols(2)
            .gap(space(2.0))
            .child(field(t!("showmenu.scope"), scope).col_span(2))
            .child(self.number(Number::Fade))
            .child(field(t!("curve.others"), div().flex().child(curve)))
    }

    /// How cue numbers read.
    pub fn numbering<V: SettingsOwner>(
        &self,
        settings: &ShowPreset,
        locked: bool,
        lock: Option<AnyElement>,
        window: &Window,
        cx: &Context<V>,
    ) -> Div {
        let schemes = vec![
            Choice::new(Numbering::Decimal, t!("showmenu.numbering.decimal")),
            Choice::new(Numbering::Parts, t!("showmenu.numbering.parts")),
        ];
        let owner = cx.entity().downgrade();
        let label = t!("showmenu.numbering");
        let scheme = select(
            "numbering",
            schemes,
            &settings.numbering,
            locked,
            label.clone(),
            move |numbering, _, cx| edit_from(&owner, |_| Change::Numbering(numbering), cx),
        );
        section(2.5)
            .child(heading(t!("showmenu.numbers"), lock, window))
            .child(field(label, scheme))
            .child(hint(t!("showmenu.numbering_hint")).mt(space(-1.0)))
    }

    pub fn limits(&self, lock: Option<AnyElement>, window: &Window) -> Div {
        section(2.5)
            .child(heading(t!("showmenu.limits"), lock, window))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(space(2.0))
                    .child(self.number(Number::MinDb))
                    .child(self.number(Number::MaxDb)),
            )
            .child(hint(t!("showmenu.limits_hint")).mt(space(-1.0)))
    }

    pub fn normalization<V: SettingsOwner>(
        &self,
        settings: &ShowPreset,
        locked: bool,
        lock: Option<AnyElement>,
        window: &Window,
        cx: &Context<V>,
    ) -> Div {
        let owner = cx.entity().downgrade();
        let normalize_new = checkbox(
            "normalize-new",
            settings.normalize_on_import,
            locked,
            t!("showmenu.normalize_new"),
            move |on_import, _, cx| {
                edit_from(
                    &owner,
                    |settings| Change::Normalization { target: settings.loudness_target, on_import },
                    cx,
                );
            },
        );
        section(2.5)
            .child(heading(t!("showmenu.normalization"), lock, window))
            .child(self.number(Number::Target))
            .child(normalize_new)
            .child(hint(t!("showmenu.normalize_hint")).mt(space(-1.0)))
    }
}

/// Makes the change `make` gives for the settings as they are now.
fn edit<V: SettingsOwner>(owner: &mut V, make: impl FnOnce(ShowPreset) -> Change, cx: &mut Context<V>) {
    if let Some(settings) = owner.settings(cx) {
        owner.change(make(settings), cx);
    }
}

fn set_exclusive<V: SettingsOwner>(owner: &WeakEntity<V>, on: bool, cx: &mut App) {
    edit_from(owner, |settings| Change::Exclusive(Exclusive { on, ..settings.exclusive }), cx);
}

fn edit_from<V: SettingsOwner>(owner: &WeakEntity<V>, make: impl FnOnce(ShowPreset) -> Change, cx: &mut App) {
    let _ = owner.update(cx, |owner, cx| edit(owner, make, cx));
}

/// A section's heading: capitals in semibold 10.5 px, tracked by 0.07 em, `muted_foreground`; `lock` after it.
pub fn heading(label: String, lock: Option<AnyElement>, window: &Window) -> AnyElement {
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

/// A section below a line in `line`.
pub fn section(gap: f32) -> Div {
    div().flex().flex_col().gap(space(gap)).border_t_1().border_color(rgb(color::LINE)).pt(space(3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_changes_only_its_own_setting() {
        let settings = ShowPreset { normalize_on_import: true, ..ShowPreset::default() };
        for which in Number::ALL {
            let mut changed = settings.clone();
            which.change(-12.0, settings.clone()).apply(&mut changed);
            assert_eq!(which.value(&changed), -12.0);
            for other in Number::ALL.into_iter().filter(|other| *other != which) {
                assert_eq!(other.value(&changed), other.value(&settings), "{which:?} changed {other:?}");
            }
            assert!(changed.normalize_on_import);
        }
    }
}
