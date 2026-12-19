//! The big, zoomable waveform of one sound cue, with its time fields, for setting start, end, fades, vamps and marks by
//! ear: the preview plays the file from any position. Edits stay in the dialog's draft until "Done" applies them as one
//! undo step (`update_cue`); meanwhile undo and redo step through the draft ([`DraftHistory`]) and Space works the
//! player instead of GO (where GO does not win: `crate::keys`), I, O and M set the start, the end and a mark where it
//! plays or the cursor is. A cue deleted meanwhile closes it; closing it stops the
//! cue's preview. In show mode nothing can be changed, but the file can be played.

use std::rc::Rc;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle,
    SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_core::Action;
use jq_show::{Cue, CueId, CueKind, SoundCue, Vamp};

use super::edit::{Draft, edit_footer_with, leave, send_edit};
use crate::assets::Icon;
use crate::cue::rate_label;
use crate::draft_history::DraftHistory;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::keys::PlayerKey;
use crate::layout::Mode;
use crate::options::curve_choices;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::waveform::peaks::{Peaks, audible_range};
use crate::waveform::timeline::{Shown, Timeline, TimelineEvent};
use crate::waveform::{Edge, Times, trim_times};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, NumberField, NumberSpec, Tip, TipExt, checkbox, close_button,
    commit_typing, dialog_body, dialog_box, dialog_header_with, field, ghost, hint, icon, kbd, mark_list,
    outline, outline_content, outline_icon, primary, select, step_run, with_mark,
};

/// "Before the end" plays from this many seconds before the end.
const END_LEAD: f64 = 5.0;
/// The dialog's width.
const WIDTH: f32 = 1280.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 820.0;

pub struct WaveformDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    cue: CueId,
    /// The cue's values when the dialog opened, and the edited ones.
    initial: Times,
    draft: Times,
    history: DraftHistory<Times>,
    timeline: Entity<Timeline>,
    saving: bool,
    trimming: bool,
    /// The dialog itself, which has the focus first.
    focus: FocusHandle,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for WaveformDialog {}

fn sound(cue: &Cue) -> Option<&SoundCue> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound),
        _ => None,
    }
}

/// Where a sound with `times` ends: its end, at most the file's (of `duration` seconds).
fn end_of(times: &Times, duration: f64) -> f64 {
    times.end.unwrap_or(duration).min(duration)
}

/// Puts the start at `at`, before the end (of a file of `duration` seconds).
fn start_at(times: &mut Times, at: f64, duration: f64) {
    times.start = at.min(end_of(times, duration) - 0.01);
}

/// Puts the end at `at`, after the start.
fn end_at(times: &mut Times, at: f64) {
    times.end = Some(at.max(times.start + 0.01));
}

/// Where the vamp drawn as the `i`th of `before` is in `times` now. What was typed in a vamp's field since may have
/// changed one vamp and sorted them anew: if it is not there as drawn, it is the one that was not drawn.
fn vamp_at(times: &Times, before: &[Vamp], i: usize) -> Option<usize> {
    let same = times.vamps.iter().position(|vamp| *vamp == before[i]);
    same.or_else(|| times.vamps.iter().position(|vamp| !before.contains(vamp)))
}

/// Whether the waveform dialog can show `cue`: a sound cue whose file is there.
pub fn can_open(store: &Store, cue: CueId) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    let Some(cue) = show.cue(cue) else {
        return false;
    };
    if sound(cue).is_none() || crate::cue::is_placeholder(cue) {
        return false;
    }
    show.view.cue_info.get(&cue.id).is_none_or(|info| !info.missing && !info.importing)
}

impl WaveformDialog {
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        cue: CueId,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = store
            .read(cx)
            .show
            .as_ref()
            .and_then(|show| show.cue(cue))
            .and_then(sound)
            .map(Times::of)
            .unwrap_or_else(|| Times::of(&SoundCue::placeholder()));
        let timeline = cx.new(Timeline::new);
        let subscriptions = vec![
            // A cue deleted meanwhile (undo, another edit) closes the dialog.
            cx.observe(&store, move |this, store, cx| {
                let gone = store
                    .read(cx)
                    .show
                    .as_ref()
                    .and_then(|show| show.cue(this.cue))
                    .and_then(sound)
                    .is_none();
                if gone {
                    cx.emit(DismissEvent);
                }
                cx.notify();
            }),
            cx.observe(&timeline, |_, _, cx| cx.notify()),
            cx.subscribe(&timeline, |this, _, event: &TimelineEvent, cx| match event {
                TimelineEvent::Commit(times) => this.commit(times.clone(), cx),
                TimelineEvent::Scrub(secs) => {
                    if this.preview(cx).is_some() {
                        this.play_from(*secs, cx);
                    }
                }
            }),
            // Closing it stops its preview.
            cx.on_release(move |this, cx| {
                let store = this.store.read(cx);
                if store.state.preview.as_ref().is_some_and(|preview| preview.cue == this.cue) {
                    store.act(Action::StopPreview);
                }
            }),
        ];
        Self {
            store,
            host,
            cue,
            draft: initial.clone(),
            initial,
            history: DraftHistory::default(),
            timeline,
            saving: false,
            trimming: false,
            focus: cx.focus_handle(),
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

    fn draft_state(&self, cx: &App) -> Draft {
        let locked = self.locked(cx);
        Draft {
            dirty: !locked && self.draft != self.initial,
            valid: true,
            locked,
            saving: self.saving,
            stays: false,
        }
    }

    fn preview_set(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.view.settings.preview_enabled())
    }

    /// The cue's preview, if it runs.
    fn preview(&self, cx: &App) -> Option<crate::model::Preview> {
        self.store.read(cx).state.preview.clone().filter(|preview| preview.cue == self.cue)
    }

    /// What the times show: the dragged copy while a handle moves, else the draft.
    fn shown(&self, cx: &App) -> Times {
        self.timeline.read(cx).dragged().cloned().unwrap_or_else(|| self.draft.clone())
    }

    /// Where the preview plays, else the cursor (what the position buttons take).
    fn here(&self, cx: &App) -> Option<f64> {
        match self.preview(cx).filter(|preview| preview.playing) {
            Some(preview) => Some(round_ms(preview.position)),
            None => self.timeline.read(cx).cursor(),
        }
    }

    /// Into the draft only; "Done" sends it.
    fn commit(&mut self, next: Times, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let before = std::mem::replace(&mut self.draft, next);
        self.history.record(before, &self.draft, step_run(cx));
        cx.notify();
    }

    /// Changes the draft with `change`.
    fn change(&mut self, change: impl FnOnce(&mut Times), cx: &mut Context<Self>) {
        let mut next = self.draft.clone();
        change(&mut next);
        self.commit(next, cx);
    }

    /// Where the sound ends: its end, else the file's.
    fn end(&self, cx: &App) -> f64 {
        end_of(&self.shown(cx), self.timeline.read(cx).duration(cx))
    }

    /// A click handler running `f` once what a field still holds is in the draft, which would otherwise follow later
    /// and undo what `f` did.
    fn on_press(
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, window, cx| {
            // Outside the dialog's update: the field writes into the draft at once.
            commit_typing(window, cx);
            let _ = this.update(cx, |this, cx| f(this, cx));
        }
    }

    fn play_from(&self, secs: f64, cx: &App) {
        self.store.read(cx).post(Request::PreviewAt(self.cue, secs.max(0.0), None));
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.preview(cx).is_some() {
            self.store.read(cx).act(Action::StopPreview);
        } else {
            let from = self.timeline.read(cx).cursor().unwrap_or(self.shown(cx).start);
            self.play_from(from, cx);
        }
    }

    /// Moves the start or end onto the file's audible part (found from its peaks); a silent file says so.
    fn trim(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let (Some(show), Some(file)) =
            (store.show.as_ref(), store.show.as_ref().and_then(|show| show.cue(self.cue)).and_then(sound))
        else {
            return;
        };
        let (media_dir, file) = (show.view.media_dir.clone(), file.file.clone());
        let cache = Peaks::cache(cx);
        self.trimming = true;
        cx.notify();
        let reading = cx.background_executor().spawn(async move { audible_range(&cache, &media_dir, &file) });
        cx.spawn(async move |this, cx| {
            let audible = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.trimming = false;
                match audible {
                    Ok(Some(audible)) => {
                        let duration = this.timeline.read(cx).duration(cx);
                        let next = trim_times(&this.draft, edge, audible, duration);
                        this.commit(next, cx);
                    }
                    Ok(None) => {
                        this.store.update(cx, |store, cx| store.note("wave.trim_silent", Vec::new(), cx))
                    }
                    Err(detail) => this.store.update(cx, |store, cx| store.fail(detail, cx)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// "Done": the draft onto the cue as it is now, as one undo step; nothing changed, it just closes.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_state(cx);
        if !draft.can_apply() {
            return;
        }
        if !draft.dirty {
            cx.emit(DismissEvent);
            return;
        }
        let Some(mut cue) = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.cue)).cloned()
        else {
            return;
        };
        if let CueKind::Sound(sound) = &mut cue.kind {
            self.draft.apply_to(sound);
        }
        self.saving = true;
        let op = EditOp::UpdateCue { cue: Box::new(cue) };
        send_edit(&self.store, op, |this: &mut Self| this.saving = false, cx);
    }

    /// Play/Stop, from the start, before the end, the range; trimming; where it plays or the cursor; the zoom.
    fn toolbar(&self, duration: f64, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let preview_set = self.preview_set(cx);
        let preview = self.preview(cx);
        let small = |glyph: Icon| icon(glyph, px(14.0));
        let tipped = |id: &'static str, tip: String, button: crate::widgets::Button| {
            div().id(id).flex().with_tip(Tip::new(tip)).child(button)
        };

        let (glyph, label) = if preview.is_some() {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play"))
        };
        let play_tip = if preview_set {
            Tip::new(t!("wave.play_tip")).keys(t!("key.space"))
        } else {
            Tip::new(t!("runner.no_preview_output"))
        };
        let play = div().id("wave-play-tip").flex().with_tip(play_tip).child(
            primary("wave-play")
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(label.clone())
                .toggled(preview.is_some())
                .disabled(!preview_set)
                .on_click(Self::on_press(Self::toggle_play, cx))
                .child(outline_content().child(small(glyph)).child(label)),
        );
        let from_start = tipped(
            "wave-from-start-tip",
            t!("wave.from_start_tip"),
            outline("wave-from-start", preview_set)
                .accessibility_label(t!("wave.from_start"))
                .on_click(Self::on_press(|this, cx| this.play_from(this.shown(cx).start, cx), cx))
                .child(outline_content().child(small(Icon::SkipBackFill)).child(t!("wave.from_start"))),
        );
        let before_end = tipped(
            "wave-before-end-tip",
            t!("wave.before_end_tip", secs = END_LEAD),
            outline("wave-before-end", preview_set && duration > 0.0)
                .accessibility_label(t!("shortcuts.before_end"))
                .on_click(Self::on_press(|this, cx| this.play_from(this.end(cx) - END_LEAD, cx), cx))
                .child(
                    outline_content().child(small(Icon::SkipForwardFill)).child(t!("shortcuts.before_end")),
                ),
        );
        let range = tipped(
            "wave-range-tip",
            t!("wave.range_tip"),
            ghost("wave-range", preview_set && duration > 0.0)
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(t!("wave.range"))
                .on_click(Self::on_press(
                    |this, cx| {
                        let (start, end) = (this.shown(cx).start, this.end(cx));
                        this.store.read(cx).post(Request::PreviewAt(this.cue, start, Some(end)));
                    },
                    cx,
                ))
                .child(
                    outline_content().child(icon(Icon::SpeakerHighFill, px(16.0))).child(t!("wave.range")),
                ),
        );
        let can_trim = !locked && !self.trimming && duration > 0.0;
        let trim_start = tipped(
            "wave-trim-start-tip",
            t!("wave.trim_start_tip"),
            outline("wave-trim-start", can_trim)
                .accessibility_label(t!("wave.trim_start"))
                .on_click(Self::on_press(|this, cx| this.trim(Edge::Start, cx), cx))
                .child(outline_content().child(small(Icon::ArrowLineRight)).child(t!("wave.trim_start"))),
        )
        .ml(space(3.0));
        let trim_end = tipped(
            "wave-trim-end-tip",
            t!("wave.trim_end_tip"),
            outline("wave-trim-end", can_trim)
                .accessibility_label(t!("wave.trim_end"))
                .on_click(Self::on_press(|this, cx| this.trim(Edge::End, cx), cx))
                .child(outline_content().child(small(Icon::ArrowLineLeft)).child(t!("wave.trim_end"))),
        );
        let playhead = preview.filter(|preview| preview.playing).map(|preview| preview.position);
        let cursor = self.timeline.read(cx).cursor();
        let status = div()
            .id("wave-status")
            .ml(space(3.0))
            .font_family(font::MONO)
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::FG_2))
            .map(|this| match (playhead, cursor) {
                (Some(at), _) => {
                    this.child(div().text_color(rgb(color::GO)).child(format!("▶ {}", fmt_position(at))))
                }
                (None, Some(at)) => this.child(t!("wave.cursor", time = fmt_position(at))),
                (None, None) => {
                    this.child(div().text_color(rgb(color::MUTED_FOREGROUND)).child(t!("wave.cursor_hint")))
                }
            })
            .test_support();

        let timeline = self.timeline.read(cx);
        let (zoom, max_zoom) = (timeline.zoom(), timeline.max_zoom(cx));
        let zoom_button = |id: &'static str, glyph: Icon, label: String, enabled: bool, to: f64| {
            let timeline = self.timeline.clone();
            tipped(
                id,
                label.clone(),
                ghost(SharedString::from(format!("{id}-button")), enabled)
                    .size(space(7.0))
                    .rounded(radius::MD)
                    .accessibility_label(label)
                    .on_click(move |_, _, cx| {
                        timeline.update(cx, |timeline, cx| timeline.set_zoom(to, None, cx))
                    })
                    .child(div().flex().child(icon(glyph, px(19.2)))),
            )
        };
        let zooms = div()
            .ml_auto()
            .flex()
            .items_center()
            .gap(space(1.0))
            .child(zoom_button(
                "wave-zoom-out",
                Icon::MagnifyingGlassMinus,
                t!("wave.zoom_out"),
                zoom > 1.0,
                zoom / 2.0,
            ))
            .child(zoom_button(
                "wave-zoom-in",
                Icon::MagnifyingGlassPlus,
                t!("wave.zoom_in"),
                zoom < max_zoom,
                zoom * 2.0,
            ))
            .child(zoom_button(
                "wave-zoom-all",
                Icon::ArrowsOutLineHorizontal,
                t!("wave.whole_file"),
                zoom > 1.0,
                1.0,
            ));

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.5))
            .child(play)
            .child(from_start)
            .child(before_end)
            .child(range)
            .child(trim_start)
            .child(trim_end)
            .child(status)
            .child(zooms)
    }

    /// A button that sets a value to `here`.
    #[allow(clippy::too_many_arguments)]
    fn at_here(
        &self,
        id: &str,
        tip: Tip,
        label: String,
        here: Option<f64>,
        locked: bool,
        apply: impl Fn(&mut Times, f64) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let enabled = here.is_some() && !locked;
        div()
            .id(SharedString::from(format!("{id}-tip")))
            .flex()
            .flex_none()
            .with_tip(tip)
            .child(
                outline_icon(SharedString::from(id.to_owned()), Icon::Crosshair, enabled)
                    .accessibility_label(label)
                    .on_click(Self::on_press(
                        move |this, cx| {
                            if let Some(at) = here {
                                this.change(|times| apply(times, at), cx);
                            }
                        },
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// A number field in seconds (to the millisecond, in steps of 0.01, optional, up to `max`) bound to the draft by
    /// `set`; empty, a step starts at `max` (an end left at the file's end).
    #[allow(clippy::too_many_arguments)]
    fn seconds(
        &self,
        key: &str,
        name: String,
        placeholder: String,
        value: Option<f64>,
        max: Option<f64>,
        locked: bool,
        set: impl Fn(&mut Times, Option<f64>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let name: SharedString = name.into();
        let field = window.use_keyed_state(SharedString::from(key.to_owned()), cx, |window, cx| {
            NumberField::new(name.clone(), NumberSpec::default(), window, cx)
        });
        let this = cx.entity().downgrade();
        field.update(cx, |field, cx| {
            field.on_change(move |secs, _, cx| {
                let set = &set;
                let _ = this.update(cx, |this, cx| this.change(|times| set(times, secs), cx));
            });
            let spec = NumberSpec { min: Some(0.0), max, step: 0.01, integer: false, optional: true };
            field.configure(spec, None, placeholder.into(), window, cx);
            field.step_from(max);
            field.set_name(name, cx);
            field.show(value.map(round_ms), locked, window, cx);
        });
        field
    }

    /// The fields: start, end, the fades, the end fade and curve; beside them vamps and marks.
    fn times(
        &self,
        here: Option<f64>,
        duration: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let times = self.shown(cx);
        // Start and end lie within the file, once its length is known.
        let length = (duration > 0.0).then_some(duration);
        let row = |field: Entity<NumberField>, button: gpui_kit::AnyElement| {
            div().flex().gap(space(1.5)).child(div().flex_1().min_w_0().child(field)).child(button)
        };
        let start_field = self.seconds(
            "wf-start",
            t!("wave.start_s"),
            t!("overrides.file_start"),
            Some(times.start),
            length,
            locked,
            |t, v| t.start = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let end_field = self.seconds(
            "wf-end",
            t!("wave.end_s"),
            t!("overrides.file_end"),
            times.end,
            length,
            locked,
            |t, v| t.end = v.map(round_ms),
            window,
            cx,
        );
        let fade_in_field = self.seconds(
            "wf-fade-in",
            t!("wave.fade_in_s"),
            String::new(),
            Some(times.fade_in),
            None,
            locked,
            |t, v| t.fade_in = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let fade_out_field = self.seconds(
            "wf-fade-out",
            t!("wave.fade_out_s"),
            String::new(),
            Some(times.fade_out),
            None,
            locked,
            |t, v| t.fade_out = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let start_here = self
            .at_here(
                "wf-start-here",
                Tip::new(t!("wave.set_start")).keys(PlayerKey::Start.name()),
                t!("wave.start_to_pos"),
                here,
                locked,
                move |t, at| start_at(t, at, duration),
                cx,
            )
            .into_any_element();
        let end_here = self
            .at_here(
                "wf-end-here",
                Tip::new(t!("wave.set_end")).keys(PlayerKey::End.name()),
                t!("wave.end_to_pos"),
                here,
                locked,
                end_at,
                cx,
            )
            .into_any_element();
        let fade_in_here = self
            .at_here(
                "wf-fade-in-here",
                Tip::new(t!("wave.set_fade_in")),
                t!("wave.fade_in_to_pos"),
                here,
                locked,
                |t, at| t.fade_in = round_ms((at - t.start).max(0.0)),
                cx,
            )
            .into_any_element();
        let fade_out_here = self
            .at_here(
                "wf-fade-out-here",
                Tip::new(t!("wave.set_fade_out")),
                t!("wave.fade_out_from_pos"),
                here,
                locked,
                move |t, at| {
                    t.fade_out = round_ms((end_of(t, duration) - at).max(0.0));
                    t.end_fade = true;
                },
                cx,
            )
            .into_any_element();
        let this = cx.entity().downgrade();
        let end_fade =
            checkbox("wf-end-fade", times.end_fade, locked, t!("wave.end_fade"), move |on, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.end_fade = on, cx));
            });
        let this = cx.entity().downgrade();
        let curve = select(
            "wf-curve",
            curve_choices(),
            &times.curve,
            locked,
            t!("field.curve"),
            move |curve, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.curve = curve, cx));
            },
        );
        let label = |text_: String| div().child(text_);
        let left = div()
            .grid()
            .grid_cols(2)
            .content_start()
            .gap(space(3.0))
            .child(field(label(t!("wave.start_s")), row(start_field, start_here)))
            .child(field(label(t!("wave.end_s")), row(end_field, end_here)))
            .child(field(label(t!("wave.fade_in_s")), row(fade_in_field, fade_in_here)))
            .child(field(label(t!("wave.fade_out_s")), row(fade_out_field, fade_out_here)))
            .child(div().self_end().pb(space(2.0)).child(end_fade))
            .child(field(label(t!("field.curve")), curve));

        let vamps: Vec<_> = (0..times.vamps.len())
            .map(|i| self.vamp_row(i, &times.vamps, here, locked, window, cx).into_any_element())
            .collect();
        let add_vamp = div().id("wf-vamp-add-tip").flex().with_tip(Tip::new(t!("wave.add_vamp_tip"))).child(
            outline("wf-vamp-add", !locked)
                .accessibility_label(t!("sound_main.add_vamp"))
                .on_click(Self::on_press(
                    move |this, cx| {
                        this.change(
                            |times| {
                                // At the position (or after the last vamp), 4 s long.
                                let after = times.vamps.last().map_or(times.start, |vamp| vamp.end);
                                let from = here.unwrap_or(after);
                                times.vamps.push(Vamp { start: from, end: round_ms(from + 4.0) });
                                times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .child(outline_content().child(t!("sound_main.add_vamp"))),
        );
        let this = cx.entity().downgrade();
        let marks = mark_list(
            "wf",
            &times.marks,
            here,
            Tip::new(t!("wave.mark_tip")).keys(PlayerKey::Mark.name()),
            locked,
            move |marks, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.marks = marks, cx));
            },
            window,
            cx,
        );
        let caption =
            |text_: String| div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_);
        let lists = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(1.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.5))
                    .child(caption(t!("wave.vamps_s")))
                    .children(vamps)
                    .child(div().flex().child(add_vamp)),
            )
            .child(div().flex().flex_col().gap(space(1.5)).child(caption(t!("wave.marks_for"))).child(marks));
        let right = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, lists, cx)
            .id("wf-lists")
            .m(-space(1.0))
            .max_h(space(56.0))
            .min_w_0();
        div().grid().grid_cols(2).gap(space(6.0)).min_w_0().child(left).child(right)
    }

    fn vamp_row(
        &self,
        i: usize,
        vamps: &[Vamp],
        here: Option<f64>,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (number, vamp) = (i + 1, vamps[i]);
        let before: Rc<[Vamp]> = vamps.into();
        let set_edge = |times: &mut Times, at: usize, start: bool, value: f64| {
            if let Some(vamp) = times.vamps.get_mut(at) {
                if start {
                    vamp.start = value;
                } else {
                    vamp.end = value;
                }
            }
            times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
        };
        let edge = |start: bool, window: &mut Window, cx: &mut Context<Self>| {
            let (key, name, value) = if start {
                (format!("wf-vamp-{i}-start"), t!("sound_main.vamp_start", number = number), vamp.start)
            } else {
                (format!("wf-vamp-{i}-end"), t!("sound_main.vamp_end", number = number), vamp.end)
            };
            let field = self.seconds(
                &key,
                name,
                String::new(),
                Some(value),
                None,
                locked,
                move |times, secs| {
                    if let Some(secs) = secs {
                        set_edge(times, i, start, round_ms(secs));
                    }
                },
                window,
                cx,
            );
            div().w(space(24.0)).flex_none().child(field)
        };
        let start_field = edge(true, window, cx);
        let end_field = edge(false, window, cx);
        let start_here = self.at_here(
            &format!("wf-vamp-{i}-start-here"),
            Tip::new(t!("wave.set_vamp_start")),
            t!("wave.vamp_start_to_pos", number = number),
            here,
            locked,
            {
                let before = before.clone();
                move |times, at| {
                    if let Some(i) = vamp_at(times, &before, i) {
                        set_edge(times, i, true, at);
                    }
                }
            },
            cx,
        );
        let end_here = self.at_here(
            &format!("wf-vamp-{i}-end-here"),
            Tip::new(t!("wave.set_vamp_end")),
            t!("wave.vamp_end_to_pos", number = number),
            here,
            locked,
            {
                let before = before.clone();
                move |times, at| {
                    if let Some(i) = vamp_at(times, &before, i) {
                        set_edge(times, i, false, at);
                    }
                }
            },
            cx,
        );
        let remove = ghost(("wf-vamp-remove", i), !locked)
            .size(space(7.0))
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(t!("sound_main.vamp_remove", number = number))
            .on_click(Self::on_press(
                move |this, cx| {
                    this.change(
                        |times| {
                            if let Some(i) = vamp_at(times, &before, i) {
                                times.vamps.remove(i);
                            }
                        },
                        cx,
                    )
                },
                cx,
            ))
            .child(div().flex().child(icon(Icon::X, px(16.0))));
        div()
            .id(("wf-vamp", i))
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(
                div()
                    .w(space(14.0))
                    .flex_none()
                    .text(text::XS)
                    .text_color(rgb(color::VAMP_SOFT))
                    .child(t!("sound_main.vamp", number = number)),
            )
            .child(start_field)
            .child(start_here)
            .child(div().text_color(rgb(color::MUTED_FOREGROUND)).child("–"))
            .child(end_field)
            .child(end_here)
            .child(remove)
            .test_support()
    }
}

impl DialogView for WaveformDialog {
    fn label(&self, cx: &App) -> SharedString {
        let cue = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.cue));
        let number = cue.map(|cue| cue.number.clone()).unwrap_or_default();
        let title = cue
            .map(|cue| cue.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| t!("group.untitled"));
        format!("{} · {title}", t!("wave.title", number = number)).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft_state, &self.host, Self::apply, window, cx);
    }

    fn claims_undo(&self) -> bool {
        true
    }

    /// One step of the draft's history; not while a handle is dragged.
    fn undo(&mut self, redo: bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) || self.timeline.read(cx).dragged().is_some() {
            return;
        }
        let current = self.draft.clone();
        let next = if redo { self.history.redo(current) } else { self.history.undo(current) };
        if let Some(next) = next {
            self.draft = next;
            cx.notify();
        }
    }

    fn has_player(&self) -> bool {
        true
    }

    fn player(&mut self, key: PlayerKey, _: &mut Window, cx: &mut Context<Self>) {
        if key == PlayerKey::Play {
            if self.preview_set(cx) {
                self.toggle_play(cx);
            }
            return;
        }
        let Some(at) = self.here(cx) else { return };
        let duration = self.timeline.read(cx).duration(cx);
        self.change(
            |times| match key {
                PlayerKey::Play => {}
                PlayerKey::Start => start_at(times, at, duration),
                PlayerKey::End => end_at(times, at),
                PlayerKey::Mark => times.marks = with_mark(&times.marks, at),
            },
            cx,
        );
    }
}

impl Render for WaveformDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state(cx);
        let locked = draft.locked;
        let store = self.store.read(cx);
        let Some((show, cue)) =
            store.show.as_ref().and_then(|show| show.cue(self.cue).map(|cue| (show, cue)))
        else {
            return div().into_any_element();
        };
        let Some(sound) = sound(cue) else {
            return div().into_any_element();
        };
        let info = show.view.cue_info.get(&self.cue).cloned().unwrap_or_default();
        let shown = Shown {
            media_dir: show.view.media_dir.clone(),
            file: sound.file.clone(),
            version: info.file_version,
            file_duration: info.file_duration,
            times: self.draft.clone(),
            locked,
            playhead: store
                .state
                .preview
                .as_ref()
                .filter(|p| p.cue == self.cue && p.playing)
                .map(|p| p.position),
            floor_db: show.view.show.level_limits.min_db,
        };
        let rate = sound.speed.rate;
        let title = self.label(cx);
        self.timeline.update(cx, |timeline, cx| timeline.show(shown, cx));
        let duration = self.timeline.read(cx).duration(cx);
        let here = self.here(cx);

        let header_title = div().flex().items_baseline().child(title).when(locked, |this| {
            this.child(
                div()
                    .ml(space(2.0))
                    .font_weight(gpui_kit::FontWeight::NORMAL)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("wave.locked")),
            )
        });
        let hints = div()
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.0))
            .child(format!("{} ·", t!("wave.hint_double")))
            .child(kbd_with(format!("{} +", t!("key.ctrl")), icon(Icon::MouseScroll, px(12.0))))
            .child(format!("{} ·", t!("wave.hint_zoom")))
            .child(kbd(t!("key.space")))
            .child(t!("wave.hint_play"));
        let rate_hint = (rate != 100.0)
            .then(|| hint(t!("wave.rate_hint", rate = rate_label(rate))).text_color(rgb(color::FADE)));

        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(space(3.0))
            .p(space(4.0))
            .child(self.toolbar(duration, locked, cx))
            .child(self.timeline.clone())
            .child(hints)
            .children(rate_hint)
            .child(self.times(here, duration, locked, window, cx));
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        dialog_box("waveform-dialog", px(WIDTH), window)
            .track_focus(&self.focus)
            .h(height)
            .child(
                dialog_header_with(header_title).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer_with(draft, t!("common.done"), String::new(), Self::cancel, Self::apply, cx))
            .test_support()
            .into_any_element()
    }
}

/// A key with a text and an icon in it, drawn as [`kbd`] draws one.
fn kbd_with(label: String, glyph: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(space(1.0))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(color::INPUT))
        .px(space(1.5))
        .py(px(1.0))
        .font_family(font::MONO)
        .text_size(px(11.0))
        .line_height(px(16.5))
        .whitespace_nowrap()
        .text_color(rgb(color::FOREGROUND))
        .child(label)
        .child(glyph)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        Bounds, Modifiers, PinchEvent, Pixels, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext,
        WindowHandle, point,
    };
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{CueInfo, ShowModel, View};
    use crate::waveform::Stretch;
    use crate::waveform::peaks::Load;

    /// The dialog on a sound cue of 40 s with an end fade, its peaks read.
    fn dialog(
        cx: &mut TestAppContext,
        show_mode: bool,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
        crate::theme::init_test(cx);
        let kind =
            serde_json::json!({ "type": "sound", "file": "rain.wav", "end_fade": true, "fade_out": 2.0 });
        let cue = Cue::new(serde_json::from_value(kind).unwrap());
        let id = cue.id;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View { media_dir: "media".into(), ..View::default() };
        view.show.cues = vec![cue];
        view.settings.show_mode = show_mode;
        view.settings.preview_channel = Some(1);
        view.cue_info
            .insert(id, CueInfo { file_duration: Some(40.0), file_version: 1, ..CueInfo::default() });
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 8000] };
        cx.update(|cx| {
            Peaks::put(std::path::Path::new("media"), "rain.wav", 1, 8000, Load::Ready(Arc::new(peaks)), cx)
        });
        let window = cx.add_window(|_, cx| WaveformDialog::new(store, WeakEntity::new_invalid(), id, cx));
        cx.update_window(window.into(), |_, window, cx| {
            // The first frame lays the timeline out, the second places what is on it.
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        (window, rx, id)
    }

    /// Window x of `secs` on the whole file's timeline (inside its 1 px border).
    fn x_of(area: Bounds<Pixels>, secs: f32) -> Pixels {
        area.origin.x + px(1.0) + (area.size.width - px(2.0)) * (secs / 40.0)
    }

    fn updates(rx: &Receiver<Request>) -> Vec<Cue> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => match *op {
                    EditOp::UpdateCue { cue } => Some(*cue),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// A fade handle dragged goes into the draft only; undo and redo step through it; "Done" sends it as one edit.
    #[gpui_kit::test]
    fn a_dragged_fade_is_undone_and_applied_once(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            for id in ["timeline-start", "timeline-end", "timeline-fade-in", "timeline-fade-out", "wave-play"]
            {
                assert!(window.try_find(id).is_some(), "{id}");
            }
            let area = window.find("timeline").bounds();
            let from = window.find("timeline-fade-in").bounds().center();
            window.drag(from, point(x_of(area, 4.0), from.y), cx);
        })
        .unwrap();
        let fade_in =
            |cx: &mut TestAppContext| window.read_with(cx, |dialog, _| dialog.draft.fade_in).unwrap();
        assert!((fade_in(cx) - 4.0).abs() < 0.1, "{}", fade_in(cx));
        assert!(updates(&rx).is_empty(), "only the draft");
        window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
        assert_eq!(fade_in(cx), 0.0);
        window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();
        assert!((fade_in(cx) - 4.0).abs() < 0.1);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert!((sound.fade_in - 4.0).abs() < 0.1);
        assert_eq!(sound.fade_out, 2.0);
    }

    /// A click places the cursor; the crosshair sets the start there; Space plays from it; the zoom doubles.
    #[gpui_kit::test]
    fn the_cursor_sets_the_start_and_space_plays_from_it(cx: &mut TestAppContext) {
        let (window, rx, id) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
            window.click("wf-start-here", cx);
        })
        .unwrap();
        let (cursor, start) = window
            .read_with(cx, |dialog, cx| (dialog.timeline.read(cx).cursor(), dialog.draft.start))
            .unwrap();
        let cursor = cursor.expect("a cursor");
        assert!((cursor - 10.0).abs() < 0.1, "{cursor}");
        assert_eq!(start, cursor);
        rx.try_iter().for_each(drop);
        window.update(cx, |dialog, window, cx| dialog.player(PlayerKey::Play, window, cx)).unwrap();
        let played: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::PreviewAt(cue, at, until) => Some((cue, at, until)),
                _ => None,
            })
            .collect();
        assert_eq!(played, [(id, cursor, None)]);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("wave-zoom-in-button", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap(), 2.0);
    }

    /// Zoomed in, a wheel's notch glides sideways; Ctrl+wheel and a pinch zoom, the time under the pointer staying.
    /// A finger drags the handles and the scrollbar; elsewhere on the waveform it scrolls or pinches.
    #[gpui_kit::test]
    fn handles_and_scrollbar_take_a_finger(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, _rx, _) = dialog(cx, show_mode);
            cx.update_window(window.into(), |_, window, _| {
                let area = window.find("timeline").bounds();
                let start = point(x_of(area, 0.0) + px(1.0), area.center().y);
                assert_eq!(window.takes_touch_drag(start), !show_mode, "locked in show mode");
                assert!(!window.takes_touch_drag(area.center()));
            })
            .unwrap();
            window
                .update(cx, |dialog, _, cx| {
                    dialog.timeline.update(cx, |timeline, cx| timeline.set_zoom(4.0, None, cx))
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.hover("timeline", cx);
                window.render_frame(cx);
                let bar = window.find("timeline-scrollbar").bounds();
                assert!(window.takes_touch_drag(bar.center()));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn the_wheel_scrolls_and_a_pinch_zooms(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog(cx, false);
        let area = cx.update_window(window.into(), |_, window, _| window.find("timeline").bounds()).unwrap();
        let at = point(x_of(area, 10.0), area.center().y);
        let send = |cx: &mut TestAppContext, event: PlatformInput| {
            cx.update_window(window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let wheel = |lines: f32, modifiers: Modifiers| {
            PlatformInput::Scroll(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0.0, lines)),
                modifiers,
                ..Default::default()
            })
        };
        let pinch =
            |delta: f32| PlatformInput::Pinch(PinchEvent { position: at, delta, ..Default::default() });
        let zoom = |cx: &mut TestAppContext| {
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap()
        };
        // The cursor a click at the pointer sets: the time there.
        let time = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.click_at("timeline", at - area.origin, cx);
                window.render_frame(cx);
            })
            .unwrap();
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).cursor()).unwrap().expect("a cursor")
        };

        send(cx, wheel(-3.0, Modifiers::default()));
        assert_eq!(zoom(cx), 1.0);
        send(cx, pinch(1.0));
        assert!((zoom(cx) - 2.0).abs() < 1e-6, "{}", zoom(cx));
        assert!((time(cx) - 10.0).abs() < 0.1, "{}", time(cx));

        send(cx, wheel(-3.0, Modifiers::default()));
        std::thread::sleep(crate::widgets::WHEEL_GLIDE * 2);
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.render_frame(cx);
        })
        .unwrap();
        assert!(time(cx) > 10.5, "later in the file: {}", time(cx));

        send(cx, pinch(-0.5));
        assert!((zoom(cx) - 1.0).abs() < 1e-6, "{}", zoom(cx));
        send(cx, wheel(3.0, Modifiers::control()));
        assert!(zoom(cx) > 1.0);
    }

    /// I, O and M set the start, the end and a mark at the cursor; nothing in show mode, nor without a cursor.
    #[gpui_kit::test]
    fn the_keys_set_times_at_the_cursor(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, _rx, _) = dialog(cx, show_mode);
            let press = |key: PlayerKey, cx: &mut TestAppContext| {
                window.update(cx, |dialog, window, cx| dialog.player(key, window, cx)).unwrap();
                window.read_with(cx, |dialog, _| dialog.draft.clone()).unwrap()
            };
            let click = |secs: f32, cx: &mut TestAppContext| {
                cx.update_window(window.into(), |_, window, cx| {
                    let area = window.find("timeline").bounds();
                    let at = point(x_of(area, secs) - area.origin.x, area.size.height / 2.0);
                    window.click_at("timeline", at, cx);
                    window.render_frame(cx);
                })
                .unwrap();
            };
            let before = press(PlayerKey::Mark, cx);
            assert!(before.marks.is_empty(), "no cursor");
            click(10.0, cx);
            press(PlayerKey::Start, cx);
            click(20.0, cx);
            press(PlayerKey::Mark, cx);
            let times = press(PlayerKey::End, cx);
            if show_mode {
                assert_eq!(times, before);
                continue;
            }
            assert!((times.start - 10.0).abs() < 0.1, "{times:?}");
            assert!(times.end.is_some_and(|end| (end - 20.0).abs() < 0.1), "{times:?}");
            assert_eq!(times.marks, [times.end.unwrap()]);
        }
    }

    /// Show mode: no handles, nothing changes, the file still plays.
    #[gpui_kit::test]
    fn show_mode_only_plays(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, true);
        cx.update_window(window.into(), |_, window, cx| {
            assert!(window.try_find("timeline-start").is_none());
            assert!(window.try_find("wave-play").is_some());
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
            window.click("wf-start-here", cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        assert_eq!(window.read_with(cx, |dialog, _| dialog.draft.start).unwrap(), 0.0);
        assert!(updates(&rx).is_empty());
    }

    /// A time still being typed goes with "Done".
    #[gpui_kit::test]
    fn done_takes_the_time_being_typed(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, false);
        crate::dialogs::test_support::type_into_field(window, &t!("wave.start_s"), "5", cx);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert_eq!(sound.start, 5.0);
    }

    /// Removing a vamp while a time of another is being typed: the typed one stays with its new time.
    #[gpui_kit::test]
    fn removing_a_vamp_keeps_the_time_typed_in_another(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog(cx, false);
        window
            .update(cx, |dialog, _, cx| {
                dialog.draft.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 10.0, end: 12.0 }];
                cx.notify();
            })
            .unwrap();
        // Typed so that the second vamp comes before the first.
        crate::dialogs::test_support::type_into_field(
            window,
            &t!("sound_main.vamp_start", number = 2),
            "2",
            cx,
        );
        cx.update_window(window.into(), |_, window, cx| window.click(("wf-vamp-remove", 0usize), cx))
            .unwrap();
        cx.run_until_parked();
        let vamps = window.read_with(cx, |dialog, _| dialog.draft.vamps.clone()).unwrap();
        assert_eq!(vamps, [Vamp { start: 2.0, end: 12.0 }]);
    }
}
