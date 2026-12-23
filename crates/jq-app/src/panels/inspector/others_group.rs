//! What a cue with media does to the other running cues when it starts (exclusive, ducking), or the show's exclusive
//! mode for that: the choice for every edited cue, and for one cue with an effect its fade, scope and (ducking) reduction.

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window, div};
use jq_show::{Cue, CueId, Exclusive, OthersAction, OthersEffect, OthersScope};

use super::curves::CurveField;
use super::edit::{CueEdit, patch};
use super::rows::{FieldGroup, FieldRow, Rows, number_field, toggle_row};
use crate::cue::others_label;
use crate::curve::{others_way, set_others_curve};
use crate::i18n::t;
use crate::model::ShowModel;
use crate::options::others_choices;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{Choice, NumberSpec, Toggle, select_or};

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

/// The group. The show's default is for the cues of the main list: inside a group and on the soundboard it does nothing.
pub fn others_group(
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
            (show.view.show.exclusive.clone(), top_level, !top_level && all(ShowModel::is_root))
        });
    let show_label = if buttons {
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
    let mut group = FieldGroup::new(t!("others_group.on_start"))
        .row(FieldRow::new(t!("others_group.other_cues")).own(true).child(select));
    let Some(others) =
        edit.single().and_then(|cue| cue.others.clone()).filter(|others| others.effect != OthersAction::None)
    else {
        return group;
    };
    // A change to the cue's own settings.
    let set = |change: fn(&mut OthersEffect, f64)| {
        let setter = rows.setter.clone();
        move |value: Option<f64>, _: &mut Window, cx: &mut App| {
            if let Some(value) = value {
                setter.set(
                    patch(move |cue| {
                        if let Some(others) = cue.others.as_mut() {
                            change(others, value);
                        }
                    }),
                    false,
                    cx,
                )
            }
        }
    };
    let fade_label: SharedString = t!("type.fade").into();
    let fade = number_field("number-others-fade", fade_label.clone(), window, cx);
    fade.update(cx, |field, cx| {
        field.on_change(set(|others, fade| others.fade = fade));
        let spec = NumberSpec { min: Some(0.0), max: None, step: 0.1, integer: false, optional: false };
        field.configure(spec, Some("s".into()), SharedString::default(), window, cx);
        field.show(Some(others.fade), rows.locked, window, cx);
    });
    let curve = CurveField {
        id: "curve-others",
        way: others_way(&others),
        name: t!("curve.others"),
        default: others.default_curve(),
        secs: |cue| cue.others.as_ref().map(|others| others.fade),
        read: |cue| cue.others.as_ref().map(OthersEffect::curve),
        write: |cue, curve| {
            if let Some(others) = cue.others.as_mut() {
                set_others_curve(others, curve);
            }
        },
        mirror: None,
    };
    group = group.row(
        FieldRow::new(fade_label)
            .sub()
            .own(true)
            .child(div().w(space(28.0)).child(fade))
            .beside(curve.button(edit, rows, cx)),
    );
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
        let duck_label: SharedString = t!("others_group.duck").into();
        let duck = number_field("number-others-duck", duck_label.clone(), window, cx);
        duck.update(cx, |field, cx| {
            field.on_change(set(|others, duck| others.duck_db = duck));
            let spec =
                NumberSpec { min: Some(-60.0), max: Some(0.0), step: 1.0, integer: false, optional: false };
            field.configure(spec, Some("dB".into()), SharedString::default(), window, cx);
            field.show(Some(others.duck_db), rows.locked, window, cx);
        });
        group = group.row(FieldRow::new(duck_label).sub().own(true).child(div().w(space(28.0)).child(duck)));
    }
    group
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
