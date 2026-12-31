//! What a cue that sounds does to the other running cues when it starts (exclusive, ducking), or the show's exclusive
//! mode for that: the choice for every edited cue, and for one cue with an effect its scope, (ducking) reduction and mode,
//! static or level-controlled, and last its fade. A level-controlled one has settings of its own in place of the fade
//! ([`DuckKey`]), with the threshold under a meter of the sidechain level ([`KeyMeter`]). Last, whether the cue ignores
//! what others do to it.

use std::ops::RangeInclusive;

use gpui_kit::base::ValueMapping;
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Entity, SharedString, TestSupportExt, Window, div, px};
use jq_show::{Cue, CueId, DuckKey, Exclusive, OthersAction, OthersEffect, OthersScope};

use super::curves::CurveField;
use super::edit::{CueEdit, Shared, patch};
use super::rows::{
    FieldGroup, FieldRow, NumberRow, Rows, number_control, number_row, switch_line, toggle_row,
};
use crate::cue::others_label;
use crate::curve::{others_way, set_others_curve};
use crate::format::db;
use crate::i18n::t;
use crate::meters::{FLOOR_DB, KeyMeter, TOP_DB, share_of};
use crate::model::ShowModel;
use crate::options::others_choices;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    Choice, NumberSpec, SliderField, SliderSpec, Tip, TipExt, Toggle, ToggleLook, hint, select_or,
    toggle_group_with,
};

/// The choice of a cue: the show's default, or an effect of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OthersChoice {
    Show,
    Own(OthersAction),
}

/// A cue's choice, or the show's.
pub fn others_choice(cue: &Cue) -> OthersChoice {
    cue.others.as_ref().map_or(OthersChoice::Show, |others| OthersChoice::Own(others.effect))
}

/// The cue's own effect after choosing `next`: none for the show's default, else its own settings with the effect
/// chosen. A cue that had none starts with the fade and scope of the show's exclusive mode, and with its curve for a
/// fade out.
pub fn others_after(cue: &Cue, next: OthersChoice, show: &Exclusive) -> Option<OthersEffect> {
    let OthersChoice::Own(effect) = next else { return None };
    let own = cue.others.clone().unwrap_or_else(|| {
        let mut own = show.effect();
        if effect != OthersAction::FadeOut {
            own.curve = None;
        }
        own
    });
    Some(OthersEffect { effect, ..own })
}

/// The group: what the cues do to the others, and whether they ignore what those do.
pub fn others_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let ignore = switch_line(
        rows,
        "ignore-others",
        t!("others_group.ignore_name"),
        t!("others_group.ignore_text"),
        edit.value(|cue| cue.ignore_others),
        rows.setter.write(|cue, on: &bool| cue.ignore_others = *on),
        window,
        cx,
    );
    let ignore = FieldRow::new(t!("others_group.ignore")).own(true).child(ignore);
    on_start(edit, rows, store, window, cx).row(ignore)
}

/// What the cues do to the others when they start. The show's default is for the cues of the main list: inside a group
/// and on the soundboard it does nothing.
fn on_start(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let (exclusive, top_level, buttons) =
        store.read(cx).show.as_ref().map_or((Exclusive::default(), true, false), |show| {
            let all = |is: fn(&ShowModel, CueId) -> bool| edit.cues().iter().all(|cue| is(show, cue.id));
            let top_level = all(|show, id| show.position(id).is_some());
            (show.view.show.exclusive.clone(), top_level, !top_level && all(ShowModel::takes_keys))
        });
    let on_trigger = store.read(cx).show.as_ref().is_some_and(|show| {
        let show = &show.view.show;
        edit.cues().iter().all(|cue| show.is_root(cue.id) && show.own_place(cue.id).is_some())
    });
    let show_label = if on_trigger {
        t!("others_group.show_default_trigger")
    } else if buttons {
        t!("others_group.show_default_board")
    } else if top_level {
        let effect =
            if exclusive.on { t!("others_group.exclusive") } else { others_label(OthersAction::None) };
        t!("others_group.show_default", effect = effect)
    } else {
        t!("others_group.show_default_group")
    };
    let mut choices = vec![Choice::new(OthersChoice::Show, show_label)];
    choices.extend(
        others_choices().into_iter().map(|choice| Choice::new(OthersChoice::Own(choice.value), choice.label)),
    );
    let value = edit.value(others_choice).shown();
    let setter = rows.setter.clone();
    let select = select_or(
        "select-others",
        choices,
        value.as_ref(),
        t!("field.mixed").into(),
        rows.locked,
        t!("others_group.other_running"),
        move |next, _, cx| {
            let show = exclusive.clone();
            setter.set(patch(move |cue| cue.others = others_after(cue, next, &show)), false, cx)
        },
    );
    let mut group = FieldGroup::new(t!("others_group.other_cues"))
        .row(FieldRow::new(t!("others_group.on_start")).own(true).child(select));
    let Some(others) =
        edit.single().and_then(|cue| cue.others.clone()).filter(|others| others.effect != OthersAction::None)
    else {
        return group;
    };
    // (With a key the attack and release take the fade's place.)
    let key = others.key.filter(|_| others.effect == OthersAction::Duck);
    let curve = CurveField {
        id: "curve-others",
        way: others_way(&others),
        name: t!("curve.others"),
        default: others.default_curve(),
        secs: |cue| {
            let others = cue.others.as_ref()?;
            Some(
                others
                    .key
                    .filter(|_| others.effect == OthersAction::Duck)
                    .map_or(others.fade, |key| key.attack),
            )
        },
        read: |cue| cue.others.as_ref().map(OthersEffect::curve),
        write: |cue, curve| {
            if let Some(others) = cue.others.as_mut() {
                set_others_curve(others, curve);
            }
        },
        mirror: None,
    };
    let scopes = vec![
        Toggle { value: OthersScope::All, label: t!("options.others_scope.all").into() },
        Toggle { value: OthersScope::Bus, label: t!("options.others_scope.bus").into() },
        Toggle { value: OthersScope::Board, label: t!("options.others_scope.board").into() },
    ];
    let setter = rows.setter.clone();
    let scope = toggle_row(
        rows,
        "others-scope",
        t!("showmenu.scope").into(),
        t!("showmenu.scope").into(),
        scopes,
        Some(others.scope),
        move |scope, _, cx| {
            setter.set(
                patch(move |cue| {
                    if let Some(others) = cue.others.as_mut() {
                        others.scope = scope;
                    }
                }),
                false,
                cx,
            )
        },
        window,
        cx,
    );
    group = group.row(scope.sub().own(true));
    if others.effect == OthersAction::Duck {
        let duck = NumberRow {
            unit: Some("dB".into()),
            step: 1.0,
            ..NumberRow::new("others-duck", t!("others_group.duck"))
        };
        let duck = duck.within(OthersEffect::DUCK_RANGE);
        let write = |cue: &mut Cue, duck: Option<f64>| {
            if let (Some(others), Some(duck)) = (cue.others.as_mut(), duck) {
                others.duck_db = duck;
            }
        };
        let duck = number_row(rows, duck, Shared::Same(Some(others.duck_db)), write, window, cx);
        group = group.row(duck.sub().own(true));
        group = group.row(mode_row(others.key.is_some(), rows, window, cx));
    }
    let curve = curve.button(edit, rows, cx);
    match (key, edit.single()) {
        (Some(key), Some(cue)) => {
            let curve = FieldRow::new(t!("field.curve")).sub().own(true).child(div().flex().child(curve));
            group.rows(key_rows(cue, key, curve, rows, store, window, cx))
        }
        _ => {
            let fade = NumberRow { unit: Some("s".into()), ..NumberRow::new("others-fade", t!("type.fade")) };
            let fade = fade.within(OthersEffect::FADE_RANGE);
            let write = |cue: &mut Cue, fade: Option<f64>| {
                if let (Some(others), Some(fade)) = (cue.others.as_mut(), fade) {
                    others.fade = fade;
                }
            };
            let row = number_row(rows, fade, Shared::Same(Some(others.fade)), write, window, cx);
            let row = row.sub().own(true);
            group.row(row.beside(curve))
        }
    }
}

/// The choice between a static duck and a level-controlled one, and what the chosen one does.
fn mode_row(level: bool, rows: &Rows, window: &mut Window, cx: &mut App) -> FieldRow {
    let label: SharedString = t!("others_group.mode").into();
    let modes = vec![
        Toggle { value: false, label: t!("others_group.mode_static").into() },
        Toggle { value: true, label: t!("others_group.mode_level").into() },
    ];
    let setter = rows.setter.clone();
    let look = ToggleLook { small: true, disabled: rows.locked };
    let on_change = move |level: bool, _: &mut Window, cx: &mut App| {
        setter.set(
            patch(move |cue| {
                if let Some(others) = cue.others.as_mut() {
                    others.key = level.then(|| others.key.unwrap_or_default());
                }
            }),
            false,
            cx,
        )
    };
    let toggles = toggle_group_with("toggle-others-mode", modes, Some(level), look, on_change, window, cx)
        .aria_label(label.clone());
    let about = if level { t!("others_group.mode_level_hint") } else { t!("others_group.mode_static_hint") };
    FieldRow::new(label).sub().own(true).child(div().flex().child(toggles)).child(hint(about))
}

/// The settings of a level-controlled duck: the threshold with its meter, the times with their `curve`, and last what is rarely
/// changed, the hysteresis and the low cut.
fn key_rows(
    cue: &Cue,
    key: DuckKey,
    curve: FieldRow,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let mut found = vec![threshold_row(cue, key, rows, store, window, cx)];
    let times: [(&str, String, String, f64, WriteKey); 3] = [
        ("attack", t!("others_group.attack"), t!("others_group.attack_tip"), key.attack, |key, secs| {
            key.attack = secs
        }),
        ("hold", t!("others_group.hold"), t!("others_group.hold_tip"), key.hold, |key, secs| key.hold = secs),
        ("release", t!("others_group.release"), t!("others_group.release_tip"), key.release, |key, secs| {
            key.release = secs
        }),
    ];
    for (name, label, tip, value, write) in times {
        let spec = (DuckKey::TIME_RANGE, "s", 0.1);
        found.push(key_row(name, label, tip, value, spec, write, rows, window, cx));
    }
    found.push(curve);
    let hysteresis = (DuckKey::HYSTERESIS_RANGE, "dB", 1.0);
    found.push(key_row(
        "hysteresis",
        t!("others_group.hysteresis"),
        t!("others_group.hysteresis_tip"),
        key.hysteresis_db,
        hysteresis,
        |key, db| key.hysteresis_db = db,
        rows,
        window,
        cx,
    ));
    let setter = rows.setter.clone();
    let label: SharedString = t!("others_group.sidechain_low_cut").into();
    let low_cut = switch_line(
        rows,
        "others-low-cut",
        label.clone(),
        t!("others_group.sidechain_low_cut_slope"),
        Shared::Same(key.low_cut),
        move |on, _, cx| setter.set(patch(move |cue| with_key(cue, |key| key.low_cut = on)), false, cx),
        window,
        cx,
    );
    let tip: SharedString = t!("others_group.sidechain_low_cut_tip").into();
    // Only as wide as its content, so the tooltip is centred on that and not on the row.
    let low_cut = div()
        .id("others-low-cut-tip")
        .self_start()
        .max_w_full()
        .child(low_cut)
        .with_tip(Tip::new(tip))
        .test_support();
    found.push(FieldRow::new(label).sub().own(true).child(low_cut));
    found
}

/// How a number goes into the key.
type WriteKey = fn(&mut DuckKey, f64);

fn with_key(cue: &mut Cue, change: impl FnOnce(&mut DuckKey)) {
    if let Some(key) = cue.others.as_mut().and_then(|others| others.key.as_mut()) {
        change(key);
    }
}

/// A number of the key, `name` telling it apart, with what it does as its tooltip.
#[allow(clippy::too_many_arguments)]
fn key_row(
    name: &str,
    label: String,
    tip: String,
    value: f64,
    (range, unit, step): (RangeInclusive<f64>, &'static str, f64),
    write: WriteKey,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label: SharedString = label.into();
    let number = NumberRow {
        unit: Some(unit.into()),
        step,
        ..NumberRow::new(format!("others-{name}"), label.clone())
    };
    let write = move |cue: &mut Cue, value: Option<f64>| {
        if let Some(value) = value {
            with_key(cue, |key| write(key, value));
        }
    };
    let field = number_control(rows, number.within(range), Shared::Same(Some(value)), write, window, cx);
    let id = ElementId::Name(format!("others-{name}-tip").into());
    let control = field.id(id).with_tip(Tip::new(tip)).test_support();
    FieldRow::new(label).sub().own(true).child(control)
}

/// The threshold: the cue's level on the meter with a mark at it, and under that the slider that moves it (also with a
/// number), its thumb under the mark.
fn threshold_row(
    cue: &Cue,
    key: DuckKey,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let label: SharedString = t!("others_group.threshold").into();
    let meter = window.use_keyed_state("others-key-meter", cx, |_, cx| cx.new(|cx| KeyMeter::new(store, cx)));
    let meter = meter.read(cx).clone();
    meter.update(cx, |meter, cx| meter.set(cue, key.threshold_db, cx));

    let (min, max) = DuckKey::THRESHOLD_RANGE.into_inner();
    let slider = window.use_keyed_state("others-threshold", cx, |window, cx| {
        let spec = SliderSpec { min, max, step: 1.0, reset: Some(DuckKey::default().threshold_db) };
        // The meter's scale, so the thumb stands under the mark.
        let mapping = ValueMapping::custom(share_of, move |share| {
            (FLOOR_DB + share * (TOP_DB - FLOOR_DB)).clamp(min as f32, max as f32)
        });
        let number =
            NumberSpec { min: Some(min), max: Some(max), step: 1.0, integer: false, optional: false };
        let mut field = SliderField::mapped(label.clone(), spec, Some(mapping), number, window, cx)
            .remembered("others-threshold", cx);
        field.number(number, Some("dBFS".into()), window, cx);
        field.format(|value| format!("{}FS", db(Some(value))));
        field
    });
    let setter = rows.setter.clone();
    slider.update(cx, |slider, cx| {
        slider.set_name(label.clone(), cx);
        let write = |value: f64| patch(move |cue| with_key(cue, |key| key.threshold_db = value));
        setter.slide(slider, |value| value, write, cx);
        slider.show(key.threshold_db, key.threshold_db, rows.locked, window, cx);
    });
    // As wide as the slider's way: half a thumb inside it, and clear of the button beside it.
    let tip: SharedString = t!("others_group.threshold_tip").into();
    let meter = div().id("others-threshold-tip").pl(px(6.0)).pr(px(6.0) + space(8.0)).child(meter);
    // (Not on the slider, which shows its value there.)
    FieldRow::new(label).sub().own(true).child(meter.with_tip(Tip::new(tip))).child(slider)
}

#[cfg(test)]
mod tests {
    use jq_show::{CueKind, FadeCurve, SoundCue};

    use super::*;

    #[test]
    fn a_choice_of_its_own_starts_from_the_show() {
        let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let curve = Some(FadeCurve::LINEAR);
        let show = Exclusive { on: true, fade: 3.0, scope: OthersScope::Bus, curve: curve.clone() };
        assert_eq!(others_choice(&cue), OthersChoice::Show);
        let own = others_after(&cue, OthersChoice::Own(OthersAction::Duck), &show).unwrap();
        assert_eq!((own.effect, own.fade, own.scope), (OthersAction::Duck, 3.0, OthersScope::Bus));
        assert_eq!(own.curve, None, "the show's curve is one of fading out");
        let out = others_after(&cue, OthersChoice::Own(OthersAction::FadeOut), &show).unwrap();
        assert_eq!((out.fade, out.curve), (3.0, curve));
        let key = Some(jq_show::DuckKey::default());
        cue.others = Some(OthersEffect { duck_db: -20.0, key, ..own });
        let changed = others_after(&cue, OthersChoice::Own(OthersAction::FadeOut), &show).unwrap();
        assert_eq!(
            (changed.effect, changed.duck_db, changed.key),
            (OthersAction::FadeOut, -20.0, key),
            "keeps its own settings"
        );
        assert_eq!(others_after(&cue, OthersChoice::Show, &show), None);
    }
}
