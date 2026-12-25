//! The settings one playlist item plays with instead of the playlist's: a button by the item (in the colour of a timing
//! warning, or the primary colour while the item has settings of its own), its fields in a popover aligned to the
//! button's end. An empty field plays the playlist's value, shown as its placeholder; "like the playlist" takes every
//! one of them back.

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, DismissEvent, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Render, SharedString, Subscription, TestSupportExt, Window, div,
};
use jq_show::paths::file_name;
use jq_show::{
    CueId, CueKind, ItemOverrides, PAN_RANGE, PlaylistCue, PlaylistItem, RATE_MAX, RATE_MIN, TRANSPOSE_MAX,
    TimingIssue,
};

use super::edit::{Patch, patch};
use super::rows::Setter;
use crate::assets::Icon;
use crate::format::number;
use crate::i18n::t;
use crate::layout::Mode;
use crate::problems::timing_text;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    Choice, NumberField, NumberSpec, PopoverExt, Tip, TipExt, commit_typing, field, ghost_with, outline,
    popover_panel, select, warning,
};

/// Changes the own settings of item `at` of a playlist; nothing without such an item.
fn item_patch(at: usize, change: impl Fn(&mut ItemOverrides) + 'static) -> Patch {
    patch(move |cue| {
        if let CueKind::Playlist(playlist) = &mut cue.kind
            && let Some(item) = playlist.items.get_mut(at)
        {
            change(&mut item.overrides);
        }
    })
}

/// The button's tooltip: the item's timing warnings, else whether it has settings of its own.
pub fn overrides_tip(timing: &[TimingIssue], own: bool) -> String {
    if !timing.is_empty() {
        timing.iter().map(timing_text).collect::<Vec<_>>().join(" · ")
    } else if own {
        t!("overrides.own_settings")
    } else {
        t!("overrides.settings_only")
    }
}

/// The button of item `at` of `playlist` (cue `id`), opening the popover.
pub fn item_overrides(
    id: CueId,
    playlist: &PlaylistCue,
    at: usize,
    timing: &[TimingIssue],
    setter: &Setter,
    store: &Entity<Store>,
    locked: bool,
) -> AnyElement {
    let own = playlist.items.get(at).is_some_and(PlaylistItem::has_overrides);
    let tint = if !timing.is_empty() {
        color::STOP_SOFT
    } else if own {
        color::PRIMARY
    } else {
        color::MUTED_FOREGROUND
    };
    let (store, setter) = (store.clone(), setter.clone());
    ghost_with(ElementId::NamedInteger("item-overrides".into(), at as u64), !locked, tint)
        .with_icon(Icon::SlidersHorizontal, 19.2, t!("overrides.settings_of", number = at + 1))
        .with_tip(Tip::new(overrides_tip(timing, own)))
        .popover(Anchor::TopRight, move |window, cx| {
            let (store, setter) = (store.clone(), setter.clone());
            cx.new(|cx| OverridesPanel::new(store, setter, id, at, window, cx))
        })
        .into_any_element()
}

/// Which field of the popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Own {
    Start,
    End,
    Gain,
    Pan,
    Rate,
    Transpose,
    FadeIn,
    FadeOut,
}

impl Own {
    const ALL: [Own; 8] =
        [Own::Start, Own::End, Own::Gain, Own::Pan, Own::Rate, Own::Transpose, Own::FadeIn, Own::FadeOut];

    fn label(self) -> String {
        match self {
            Own::Start => t!("check.field.start"),
            Own::End => t!("overrides.end"),
            Own::Gain => t!("control.volume"),
            Own::Pan => t!("control.pan"),
            Own::Rate => t!("control.rate"),
            Own::Transpose => t!("effect.transposition"),
            Own::FadeIn => t!("check.field.fade_in"),
            Own::FadeOut => t!("check.field.fade_out"),
        }
    }

    fn unit(self) -> Option<SharedString> {
        match self {
            Own::Start | Own::End | Own::FadeIn | Own::FadeOut => Some("s".into()),
            Own::Gain => Some("dB".into()),
            Own::Pan => None,
            Own::Rate => Some("%".into()),
            Own::Transpose => Some(t!("speed.semitones").into()),
        }
    }

    /// The field's bounds; start and end lie within the item's file, of `length` seconds once read.
    fn spec(self, length: Option<f64>) -> NumberSpec {
        let (step, min, max) = match self {
            Own::Start | Own::End => (0.1, Some(0.0), length),
            Own::Gain => {
                let (min, max) = ItemOverrides::GAIN_RANGE.into_inner();
                (0.5, Some(min), Some(max))
            }
            Own::Pan => {
                let (min, max) = PAN_RANGE.into_inner();
                (0.1, Some(min), Some(max))
            }
            Own::Rate => (1.0, Some(RATE_MIN), Some(RATE_MAX)),
            Own::Transpose => (0.5, Some(-TRANSPOSE_MAX), Some(TRANSPOSE_MAX)),
            Own::FadeIn | Own::FadeOut => (0.5, Some(0.0), None),
        };
        NumberSpec { min, max, step, integer: false, optional: true }
    }

    /// The item's own value (a gain or start of 0 shows empty).
    fn value(self, own: &ItemOverrides) -> Option<f64> {
        match self {
            Own::Start => Some(own.start).filter(|start| *start != 0.0),
            Own::End => own.end,
            Own::Gain => Some(own.gain_db).filter(|gain| *gain != 0.0),
            Own::Pan => own.pan,
            Own::Rate => own.rate,
            Own::Transpose => own.transpose,
            Own::FadeIn => own.fade_in,
            Own::FadeOut => own.fade_out,
        }
    }

    /// The playlist's value it stands in for.
    fn placeholder(self, playlist: &PlaylistCue) -> String {
        match self {
            Own::Start => t!("overrides.file_start"),
            Own::End => t!("overrides.file_end"),
            Own::Gain => "±0".to_owned(),
            Own::Pan => number(playlist.pan, None),
            Own::Rate => number(playlist.speed.rate, None),
            Own::Transpose => number(playlist.speed.transpose, None),
            Own::FadeIn => number(playlist.fade_in, None),
            Own::FadeOut => number(playlist.fade_out, None),
        }
    }

    fn write(self) -> fn(&mut ItemOverrides, Option<f64>) {
        match self {
            Own::Start => |own, value| own.start = value.unwrap_or(0.0),
            Own::End => |own, value| own.end = value,
            Own::Gain => |own, value| own.gain_db = value.unwrap_or(0.0),
            Own::Pan => |own, value| own.pan = value,
            Own::Rate => |own, value| own.rate = value,
            Own::Transpose => |own, value| own.transpose = value,
            Own::FadeIn => |own, value| own.fade_in = value,
            Own::FadeOut => |own, value| own.fade_out = value,
        }
    }
}

/// The popover's content, aligned to the trigger's end, following the playlist in the show.
pub struct OverridesPanel {
    store: Entity<Store>,
    setter: Setter,
    id: CueId,
    at: usize,
    focus: FocusHandle,
    fields: Vec<(Own, Entity<NumberField>)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for OverridesPanel {}

impl Focusable for OverridesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl OverridesPanel {
    fn new(
        store: Entity<Store>,
        setter: Setter,
        id: CueId,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fields = Own::ALL
            .iter()
            .map(|&which| {
                let field = cx.new(|cx| NumberField::new(which.label(), which.spec(None), window, cx));
                let setter = setter.clone();
                field.update(cx, |field, _| {
                    field.on_change(move |value, _, cx| {
                        let write = which.write();
                        setter.set(item_patch(at, move |own| write(own, value)), false, cx)
                    })
                });
                (which, field)
            })
            .collect();
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self { store, setter, id, at, focus: cx.focus_handle(), fields, _subscriptions: subscriptions }
    }

    /// The playlist as the inspector's fields show it (the draft), the item's timing warnings, the length of its file
    /// (once read) and show mode.
    fn current(&self, cx: &App) -> Option<(PlaylistCue, Vec<TimingIssue>, Option<f64>, bool)> {
        let cue = self.setter.current(cx).filter(|cue| cue.id == self.id)?;
        let CueKind::Playlist(playlist) = cue.kind else {
            return None;
        };
        let store = self.store.read(cx);
        let show = store.show.as_ref()?;
        let info = show.info(self.id);
        let timing = info.and_then(|info| info.item_timing.get(self.at).cloned()).unwrap_or_default();
        let length = info.and_then(|info| info.item_durations.get(self.at).copied().flatten());
        Some((playlist, timing, length, show.mode() == Mode::Show))
    }
}

impl Render for OverridesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = t!("overrides.settings_of", number = self.at + 1);
        let panel = popover_panel("item-overrides-panel", label, &self.focus, cx);
        let Some((playlist, timing, length, locked)) = self.current(cx) else {
            return panel.test_support();
        };
        let Some(item) = playlist.items.get(self.at) else {
            return panel.test_support();
        };
        let own = item.overrides;
        let file = file_name(&item.file).to_owned();
        let mut cells: Vec<(Own, AnyElement)> = Vec::new();
        for (which, number_field) in &self.fields {
            let which = *which;
            number_field.update(cx, |field, cx| {
                field.set_name(which.label(), cx);
                field.configure(
                    which.spec(length),
                    which.unit(),
                    which.placeholder(&playlist).into(),
                    window,
                    cx,
                );
                // "File end" stands for the file's length.
                field.step_from(length.filter(|_| which == Own::End));
                field.show(which.value(&own), locked, window, cx);
            });
            let mut cell = field(which.label(), number_field.clone()).flex_1().min_w_0();
            if which == Own::Gain {
                // The tooltip is on the input's cell.
                cell = div().flex_1().min_w_0().child(
                    div()
                        .id("overrides-gain-tip")
                        .child(field(which.label(), number_field.clone()))
                        .with_tip(Tip::new(t!("overrides.volume_tip"))),
                );
            }
            cells.push((which, cell.into_any_element()));
        }
        // Two to a line, the timing warnings after start and end.
        let mut lines: Vec<AnyElement> = Vec::new();
        let mut cells = cells.into_iter();
        while let (Some((first, left)), Some((_, right))) = (cells.next(), cells.next()) {
            lines.push(div().flex().gap_x(space(3.0)).child(left).child(right).into_any_element());
            if first == Own::Start {
                lines.extend(timing.iter().map(timing_text).map(|text| warning(text).into_any_element()));
            }
        }
        let pitch_choices = vec![
            Choice::new(None, t!("overrides.like_playlist")),
            Choice::new(Some(true), t!("overrides.pitch_keep")),
            Choice::new(Some(false), t!("overrides.pitch_follow")),
        ];
        let (setter, at) = (self.setter.clone(), self.at);
        let pitch = select(
            "overrides-pitch",
            pitch_choices,
            &own.preserve_pitch,
            locked,
            t!("overrides.pitch"),
            move |keep: Option<bool>, _, cx| {
                setter.set(item_patch(at, move |own| own.preserve_pitch = keep), false, cx)
            },
        );
        lines.push(field(t!("overrides.pitch"), pitch).into_any_element());
        let setter = self.setter.clone();
        let reset = outline("overrides-reset", item.has_overrides() && !locked)
            .small(t!("overrides.like_playlist"))
            .on_click(move |_, window, cx| {
                // A text still being typed is taken back too.
                commit_typing(window, cx);
                setter.set(item_patch(at, |own| *own = ItemOverrides::default()), false, cx)
            });
        panel
            .child(div().flex().flex_col().gap(space(0.5)).child(
                div().truncate().text(text::arbitrary(13.0)).font_weight(FontWeight::SEMIBOLD).child(t!(
                    "overrides.item",
                    number = self.at + 1,
                    file = file
                )),
            ))
            .child(div().flex().flex_col().gap_y(space(2.0)).children(lines))
            .child(div().flex().justify_end().child(reset))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use jq_show::Cue;

    use super::*;

    #[test]
    fn the_button_tells_warnings_before_own_settings() {
        assert_eq!(overrides_tip(&[], false), t!("overrides.settings_only"));
        assert_eq!(overrides_tip(&[], true), t!("overrides.own_settings"));
        let both = overrides_tip(&[TimingIssue::StartPastEnd, TimingIssue::EndPastFile], true);
        assert_eq!(both, format!("{} · {}", t!("timing.start_past_end"), t!("timing.end_past_file")));
    }

    #[test]
    fn an_empty_field_plays_the_playlists_value() {
        let mut own = ItemOverrides::default();
        Own::Start.write()(&mut own, None);
        Own::Gain.write()(&mut own, Some(-3.0));
        assert_eq!((own.start, own.gain_db), (0.0, -3.0));
        assert_eq!(Own::Start.value(&own), None, "a start of 0 shows empty");
        assert_eq!(Own::Gain.value(&own), Some(-3.0));
        let playlist = PlaylistCue::new(vec!["a.wav".into()]);
        assert_eq!(Own::Rate.placeholder(&playlist), "100");
    }

    /// Start and end lie within the item's file once its length is known; the fades are not bound to it.
    #[test]
    fn start_and_end_stop_at_the_files_end() {
        assert_eq!(Own::Start.spec(Some(30.0)).max, Some(30.0));
        assert_eq!(Own::End.spec(Some(30.0)).max, Some(30.0));
        assert_eq!(Own::End.spec(None).max, None, "not yet read");
        assert_eq!(Own::FadeIn.spec(Some(30.0)).max, None);
        assert_eq!(Own::FadeOut.spec(Some(30.0)).max, None);
    }

    #[test]
    fn an_item_has_settings_of_its_own_or_not() {
        let playlist = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        let mut cue = Cue::new(CueKind::Playlist(playlist));
        let items = |cue: &Cue| match &cue.kind {
            CueKind::Playlist(playlist) => playlist.items.clone(),
            _ => Vec::new(),
        };
        let before = items(&cue);
        assert!(!before[0].has_overrides());
        item_patch(0, |own| own.gain_db = 0.0)(&mut cue);
        assert!(!items(&cue)[0].has_overrides(), "a gain of 0 is the playlist's");
        item_patch(1, |own| own.rate = Some(90.0))(&mut cue);
        let changed = items(&cue);
        assert!(!changed[0].has_overrides() && changed[1].has_overrides());
        assert_eq!(changed[1].file, "b.wav");
        item_patch(1, |own| *own = ItemOverrides::default())(&mut cue);
        assert_eq!(items(&cue), before);
        item_patch(5, |own| own.rate = Some(90.0))(&mut cue);
        assert_eq!(items(&cue), before, "no such item");
    }
}
