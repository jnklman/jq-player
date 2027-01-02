//! The preview of a cue, on a device of its own or beside the show.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Controller, Curve, END_BLEND, EffectParams, EffectTarget, EngineError, Event, LoopRegion,
    VoiceId, VoiceOut, VoiceParams, db_to_gain,
};
use jq_show::{Cue, CueId, CueKind, LiveCue, SILENCE_DB, SoundCue, Vamp};
use serde::Serialize;

use super::active::Seeks;
use super::standby::ready_at;
use super::start::LOOP_CROSSFADE;
use super::state::{carried_on, reported_at};
use super::targets::JUMP_CROSSFADE;
use super::{MAX_SECS, Runner, frames_of, normalize_of, secs};
use crate::effects;
use crate::inputs::{self, InputEngine};
use crate::loader::Hold;
use crate::notice::{CueName, Notice};
use crate::parts;

pub(super) struct Preview {
    pub(super) cue: CueId,
    /// Plays this version of the cue instead of the show's, which may not have it.
    pub(super) draft: Option<Draft>,
    /// Empty for a live cue.
    pub(super) path: PathBuf,
    /// The input (its id) of a live cue.
    pub(super) input: Option<String>,
    /// The frames of the file it reads first (see [`Runner::sound_places`]), held loaded and waited for.
    pub(super) places: Vec<usize>,
    /// Set once the buffer is loaded and the voice started.
    pub(super) voice: Option<VoiceId>,
    /// The voice fades in ([`PreviewSound::fades_in`]).
    fades_in: bool,
    /// Plays from here to `until` or the file's end ([`Runner::preview_at`])
    /// instead of the cue's start–end.
    pub(super) from: Option<usize>,
    until: Option<usize>,
    /// The vamp whose loop point it plays ([`Runner::preview_vamp`]).
    loop_point: Option<LoopPoint>,
    /// Seconds after it started that it stops by itself (a loop point played).
    stops_after: Option<f64>,
    pub(super) start_frame: usize,
    pub(super) end_frame: usize,
    pub(super) frame: usize,
    /// When `frame` was right (see [`reported_at`]), and the rate then.
    pub(super) frame_at: Option<Instant>,
    pub(super) seeks: Seeks,
    pub(super) rate: f32,
    pub(super) started: Option<Instant>,
    /// Its effects as the engine was told.
    pub(super) effects: Vec<EffectParams>,
    /// What it plays is over: only the tail of its effects is heard.
    over: bool,
}

/// A cue as an editor has it.
#[derive(Clone)]
pub(super) struct Draft {
    pub(super) cue: Box<Cue>,
    /// It follows what is edited while it plays ([`Runner::edit_previewed`]), as the show's cues do. Without, only a sound
    /// is given ([`Runner::preview_draft`]), and another version of it is another preview.
    follows: bool,
}

impl Draft {
    fn sound(id: CueId, sound: SoundCue) -> Self {
        Self { cue: Box::new(Cue { id, ..Cue::new(CueKind::Sound(sound)) }), follows: false }
    }

    fn whole(cue: Cue) -> Self {
        Self { cue: Box::new(cue), follows: true }
    }

    /// Whether both play the same.
    fn is_like(&self, other: &Self) -> bool {
        self.follows == other.follows && self.cue.id == other.cue.id && self.cue.kind == other.cue.kind
    }
}

fn same_draft(one: Option<&Draft>, other: Option<&Draft>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => one.is_like(other),
        (one, other) => one.is_none() && other.is_none(),
    }
}

impl Preview {
    /// One of cue `id` that is still to start, from its beginning.
    fn of(id: CueId) -> Self {
        Self {
            cue: id,
            draft: None,
            path: PathBuf::new(),
            input: None,
            places: Vec::new(),
            voice: None,
            fades_in: false,
            from: None,
            until: None,
            loop_point: None,
            stops_after: None,
            start_frame: 0,
            end_frame: 0,
            frame: 0,
            frame_at: None,
            seeks: Seeks::default(),
            rate: 1.0,
            started: None,
            effects: Vec::new(),
            over: false,
        }
    }
}

/// A vamp a preview loops in, in cue frames, and how long it plays on each
/// side of the jump back, in seconds of cue time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LoopPoint {
    start: usize,
    end: usize,
    lead: f64,
}

impl Runner {
    /// Lets previews, also one that plays, be heard at `db` in place of the
    /// settings' level of the preview output, to try it (settings dialog);
    /// `None` = at the settings' again. Never part of the settings.
    pub fn hear_preview_level(&mut self, db: Option<f64>) {
        if self.preview_level != db {
            self.preview_level = db;
            self.trim_preview();
        }
    }

    /// The level previews are heard at, linear.
    fn preview_gain(&self) -> f32 {
        let db = self.preview_level.unwrap_or(self.settings.preview_level_db);
        if db <= SILENCE_DB { 0.0 } else { db_to_gain(db.min(crate::Route::MAX_DB) as f32) }
    }

    /// Uses a separate device's engine for previews (`None` = main engine);
    /// a running preview stops.
    pub fn set_preview_engine(&mut self, engine: Option<Controller>) {
        self.stop_preview();
        self.preview_engine = engine;
        self.inputs.new_preview_engine();
    }

    /// Plays a sound cue on the preview output from `at` seconds (cue time)
    /// to `until` (default: the cue's end), at the cue's level, to find
    /// positions in it (waveform editor). A preview of the same cue already
    /// playing this way to the same end moves there instead. Never touches
    /// the show.
    pub fn preview_at(&mut self, id: CueId, at: f64, until: Option<f64>) {
        self.preview_from(id, None, at, until);
    }

    /// Like [`Runner::preview_at`], but plays `draft` (the cue as an editor
    /// has it before applying it: its parts, start, end, level, …) in
    /// place of the show's version of sound cue `id`; `at` and `until` count
    /// in the draft's cue time.
    pub fn preview_draft(&mut self, id: CueId, draft: SoundCue, at: f64, until: Option<f64>) {
        self.preview_from(id, Some(Draft::sound(id, draft)), at, until);
    }

    /// Previews `cue`, a sound or live cue that need not be in the show, as [`crate::Action::Preview`] does one that is:
    /// from its start, or stops it if it is previewed like that already.
    pub fn preview_cue(&mut self, cue: Cue) {
        self.toggle_preview(cue.id, Some(Draft::whole(cue)));
    }

    /// [`Runner::preview_at`] of a cue that need not be in the show.
    pub fn preview_cue_at(&mut self, cue: Cue, at: f64, until: Option<f64>) {
        self.preview_from(cue.id, Some(Draft::whole(cue)), at, until);
    }

    /// Lets a preview of a cue that was given whole ([`Runner::preview_cue`]) follow it as it is edited, as far as one of
    /// the show's follows the show: its effects at once, all else when it starts again.
    pub fn edit_previewed(&mut self, cue: &Cue) {
        let plays = |p: &&mut Preview| p.cue == cue.id && p.draft.as_ref().is_some_and(|draft| draft.follows);
        let Some(p) = self.preview.as_mut().filter(plays) else { return };
        let is_live = |kind: &CueKind| matches!(kind, CueKind::Live(_));
        if !cue.makes_sound() || is_live(&cue.kind) != p.input.is_some() {
            return self.stop_preview();
        }
        p.draft = Some(Draft::whole(cue.clone()));
        self.sync_effects();
    }

    /// Stops a preview of a cue that was given whole, whoever edits it having closed it.
    pub fn stop_previewed_draft(&mut self) {
        if self.preview.as_ref().is_some_and(|p| p.draft.as_ref().is_some_and(|draft| draft.follows)) {
            self.stop_preview();
        }
    }

    /// Previews cue `id` (or `draft` of it) from its start, or stops that.
    pub(super) fn toggle_preview(&mut self, id: CueId, draft: Option<Draft>) {
        // A preview from a position switches to the cue's own.
        let same = self
            .preview
            .as_ref()
            .is_some_and(|p| p.cue == id && p.from.is_none() && p.draft.is_some() == draft.is_some());
        self.stop_preview();
        if !same {
            self.start_preview(id, draft, None, None, None);
        }
    }

    fn preview_from(&mut self, id: CueId, draft: Option<Draft>, at: f64, until: Option<f64>) {
        let frame = self.frame_at(at);
        let until = until.map(|secs| self.frame_at(secs));
        if let Some(p) = self.preview.as_ref().filter(|p| {
            p.cue == id
                && p.from.is_some()
                && p.until == until
                && same_draft(p.draft.as_ref(), draft.as_ref())
                && p.loop_point.is_none()
                && p.voice.is_some()
                && !p.over
        }) && let Some(sound) = self.previewed(p.cue, p.draft.as_ref())
            // Its fade-in is the cue's from its start on: moved across that, it starts anew.
            && p.fades_in == (sound.fade_in > 0.0 && frame >= self.frame_at(sound.start))
            && let Some(buffer) = self.cache.buffer(&p.path)
            && self.sound_places(sound, &p.path, frame).into_iter().all(|f| ready_at(buffer, f))
        {
            let voice = p.voice;
            if let Some(p) = self.preview.as_mut() {
                (p.from, p.start_frame, p.frame, p.frame_at) = (Some(frame), frame, frame, None);
                p.seeks.send(self.now);
            }
            let crossfade = self.engine.frames(JUMP_CROSSFADE);
            let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
            if let Some(voice) = voice
                && let Err(e) = engine.seek(voice, frame, crossfade)
            {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
            }
            return;
        }
        self.stop_preview();
        self.start_preview(id, draft, Some(frame), until, None);
    }

    /// Plays the loop point of `vamp` in `draft` (sound cue `id` as an editor
    /// has it, see [`Runner::preview_draft`]): `lead` seconds (cue time) up
    /// to the vamp's end, the jump back to its start as the show makes it,
    /// and `lead` seconds from there; then it stops by itself.
    pub fn preview_vamp(&mut self, id: CueId, draft: SoundCue, vamp: Vamp, lead: f64) {
        let lead = lead.clamp(0.0, MAX_SECS);
        let (start, end) = (self.frame_at(vamp.start), self.frame_at(vamp.end));
        let from = self.frame_at((vamp.end - lead).max(vamp.start));
        self.stop_preview();
        let point = LoopPoint { start, end, lead };
        self.start_preview(id, Some(Draft::sound(id, draft)), Some(from), None, Some(point));
    }

    /// The sound cue a preview of cue `id` plays: `draft`, or the show's.
    fn previewed<'a>(&'a self, id: CueId, draft: Option<&'a Draft>) -> Option<&'a SoundCue> {
        match draft.map_or_else(|| self.show.cue(id), |draft| Some(&draft.cue)).map(|cue| &cue.kind) {
            Some(CueKind::Sound(s)) => Some(s),
            _ => None,
        }
    }

    /// How sound cue `id` is heard in a preview (see [`PreviewSound`]);
    /// an error for another kind of cue or a placeholder.
    pub fn preview_sound(&self, id: CueId) -> Result<PreviewSound, NoPreview> {
        let Some(CueKind::Sound(s)) = self.show.cue(id).map(|c| &c.kind) else {
            return Err(NoPreview::NotSound);
        };
        self.sound_preview(s)
    }

    fn sound_preview(&self, s: &SoundCue) -> Result<PreviewSound, NoPreview> {
        if s.is_placeholder() {
            return Err(NoPreview::Placeholder);
        }
        Ok(self.preview_of(s))
    }

    /// How `s` is heard, whatever it plays.
    fn preview_of(&self, s: &SoundCue) -> PreviewSound {
        let (rate, pitch) = s.speed.factors();
        PreviewSound {
            path: self.media.resolve(&s.file),
            arranged: (s.has_parts() || s.reversed).then(|| Arc::new(s.clone())),
            start: s.start,
            end: s.end,
            gain: db_to_gain(self.level_db(s.volume_db, normalize_of(s)) as f32),
            pan: s.pan.clamp(-1.0, 1.0) as f32,
            rate: rate as f32,
            pitch: pitch as f32,
            fade_in: s.fade_in.max(0.0),
            end_fade: if s.end_fade { s.fade_out.max(0.0) } else { 0.0 },
            fade_in_curve: self.curve(&s.curves.fade_in),
            end_fade_curve: self.curve(&s.curves.fade_out),
            effects: effects::previewed(&s.effects),
        }
    }

    /// Queues a sound cue (or `draft` of it) for preview (from cue frame
    /// `from` to `until` or the file's end, or else its start–end; looping
    /// in `loop_point` to the cue's end); it starts once its file is loaded,
    /// so the show thread never waits for the disk.
    pub(super) fn start_preview(
        &mut self,
        id: CueId,
        draft: Option<Draft>,
        from: Option<usize>,
        until: Option<usize>,
        loop_point: Option<LoopPoint>,
    ) {
        let cue = draft.as_ref().map_or_else(|| self.show.cue(id), |draft| Some(&draft.cue));
        if let Some(CueKind::Live(live)) = cue.map(|cue| &cue.kind) {
            let live = live.clone();
            return self.start_live_preview(id, &live, draft);
        }
        let Some(s) = self.previewed(id, draft.as_ref()) else { return };
        if s.is_placeholder() {
            self.notices.push(Notice::PreviewPlaceholder);
            return;
        }
        if !self.settings.preview_enabled() {
            self.notices.push(Notice::NoPreviewOutput);
            return;
        }
        let path = self.media.resolve(&s.file);
        let start = from.unwrap_or_else(|| self.frame_at(s.start));
        let mut places = self.sound_places(s, &path, start);
        if let Some(point) = loop_point {
            // Where it jumps back to.
            places.extend(self.sound_places(s, &path, point.start));
        }
        if self.cache.buffer(&path).is_none() {
            self.cache.request(&path, Hold::Whole, 0);
        }
        self.preview = Some(Preview {
            draft,
            path,
            places,
            from,
            until,
            loop_point,
            start_frame: start,
            frame: start,
            ..Preview::of(id)
        });
        self.hint_streams();
        self.start_preview_when_loaded();
    }

    /// Plays a live cue on the preview output, from its start and with its fades, for as long as it lasts. With a
    /// preview engine of its own its input has to be connected there first and joins in then.
    fn start_live_preview(&mut self, id: CueId, live: &LiveCue, draft: Option<Draft>) {
        if !self.settings.preview_enabled() {
            self.notices.push(Notice::NoPreviewOutput);
            return;
        }
        let s = inputs::as_sound(live);
        self.preview = Some(Preview { draft, input: Some(live.input.clone()), ..Preview::of(id) });
        self.sync_inputs();
        let sound = self.preview_of(&s);
        let channel = self.settings.preview_first_channel();
        let trim = self.preview_gain();
        let of = if self.preview_engine.is_some() { InputEngine::Preview } else { InputEngine::Main };
        let slot = self.inputs.slot(&live.input, of);
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        let rate = engine.config().sample_rate;
        let buffer = Arc::new(AudioBuffer::live(rate, slot, AudioBuffer::ENDLESS));
        let length = |secs: f64| frames_of(secs, f64::from(rate));
        let end = sound.end.map_or(buffer.frames(), length);
        let mut params = sound.voice(buffer, 0, end, channel, |d| engine.frames(d));
        params.trim = trim;
        match engine.play(params) {
            Ok(voice) => {
                if let Some(p) = self.preview.as_mut() {
                    (p.voice, p.end_frame, p.effects) = (Some(voice), end, sound.effects);
                }
                self.tell_dry_preview(id, &live.input);
            }
            Err(e) => {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
                self.preview = None;
            }
        }
    }

    fn tell_dry_preview(&mut self, id: CueId, input: &str) {
        let draft = self.preview.as_ref().and_then(|p| p.draft.as_ref());
        let cue = draft.map_or_else(|| self.show.cue(id), |draft| Some(&draft.cue));
        if let (Some(why), Some(cue)) = (self.why_dry(input), cue) {
            let (cue, input) = (CueName::of(&self.show, cue), self.show.input_name(input).to_owned());
            self.notices.push(Notice::LiveSilent { cue, others: 0, input, why });
        }
    }

    pub(super) fn start_preview_when_loaded(&mut self) {
        let Some(p) = self.preview.as_ref().filter(|p| p.voice.is_none() && p.input.is_none()) else {
            return;
        };
        if let Some(e) = self.cache.settled_error(&p.path) {
            self.notices.push(Notice::PreviewNotLoadable { error: e.clone() });
            self.preview = None;
            return;
        }
        // A streamed file also needs the parts played first, or it would
        // start with silence.
        if !self.cache.buffer(&p.path).is_some_and(|b| p.places.iter().all(|&f| ready_at(b, f))) {
            return;
        }
        let sound = self.previewed(p.cue, p.draft.as_ref()).ok_or(NoPreview::NotSound);
        let sound = sound.and_then(|sound| self.sound_preview(sound));
        let (Ok(sound), Ok((file, _))) = (sound, self.cache.get_now(&p.path.clone())) else {
            self.preview = None;
            return;
        };
        let buffer = sound.buffer(file);
        let rate = self.engine.config().sample_rate as f64;
        let frames = |secs: f64| frames_of(secs, rate);
        let start = p.start_frame.min(buffer.frames());
        let cue_end = sound.end.map_or(buffer.frames(), frames).min(buffer.frames()).max(start);
        let end = match p.from {
            Some(_) if p.loop_point.is_none() => {
                p.until.map_or(buffer.frames(), |until| until.min(buffer.frames())).max(start)
            }
            _ => cue_end,
        };
        // The vamp as the show loops it (inside the cue's end), with it how long the preview lasts.
        let looped = p
            .loop_point
            .map(|point| (point, point.end.min(cue_end)))
            .filter(|&(point, end)| point.start < end && start < end);
        let stops_after = looped.map(|(point, loop_end)| {
            ((loop_end - start) as f64 / rate + point.lead) / f64::from(sound.rate.max(0.01))
        });
        let channel = self.settings.preview_first_channel();
        let trim = self.preview_gain();
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        let fades_in = sound.fades_in(start, f64::from(buffer.sample_rate()));
        let mut params = sound.voice(buffer, start, end, channel, |d| engine.frames(d));
        params.trim = trim;
        if let Some((point, loop_end)) = looped {
            params.loops =
                Arc::from([LoopRegion { start: point.start, end: loop_end, repeats: None, delay: 0 }]);
            params.loop_crossfade_frames = engine.frames(LOOP_CROSSFADE);
        }
        match engine.play(params) {
            Ok(voice) => {
                if let Some(p) = self.preview.as_mut() {
                    (p.voice, p.start_frame, p.end_frame, p.frame) = (Some(voice), start, end, start);
                    (p.stops_after, p.fades_in, p.effects) = (stops_after, fades_in, sound.effects);
                }
            }
            Err(e) => {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
                self.preview = None;
            }
        }
    }

    /// Lets a playing preview have the effects its cue has now. (One of a draft that is only a sound starts anew with it.)
    pub(super) fn sync_preview_effects(&mut self) -> Result<(), EngineError> {
        let Some(p) = self.preview.as_mut() else { return Ok(()) };
        let wanted = match &p.draft {
            Some(draft) if !draft.follows => return Ok(()),
            Some(draft) => Some(effects::preview_of(&draft.cue)),
            None => self.show.cue(p.cue).map(effects::preview_of),
        };
        let (Some(voice), Some(wanted)) = (p.voice, wanted) else { return Ok(()) };
        if wanted != p.effects {
            let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
            engine.set_effects(EffectTarget::Voice(voice), &wanted)?;
            p.effects = wanted;
        }
        Ok(())
    }

    /// Moves a playing preview to the level of the preview output; one still
    /// loading starts at it.
    pub(super) fn trim_preview(&mut self) {
        let Some(voice) = self.preview.as_ref().and_then(|p| p.voice) else { return };
        let gain = self.preview_gain();
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        if let Err(e) = engine.set_trim(voice, gain) {
            self.notices.push(Notice::PreviewFailed { error: e.detail() });
        }
    }

    /// Follows the preview voice's events (from either engine).
    pub(super) fn preview_event(&mut self, event: &Event, now: Instant) {
        let sample_rate = self.preview_engine.as_ref().unwrap_or(&self.engine).config().sample_rate as f64;
        let Some(p) = self.preview.as_mut() else { return };
        match *event {
            Event::Started(id) if Some(id) == p.voice => p.started = Some(now),
            Event::SourceEnded(id) if Some(id) == p.voice => p.over = true,
            Event::Position { id, frame, seeks, rate, .. }
                if Some(id) == p.voice && p.seeks.arrive(seeks, now) =>
            {
                let per_sec = sample_rate * (rate as f64).max(0.01);
                let expected = p.frame as f64 + carried_on(p.frame_at, now) * per_sec;
                let at = reported_at(Some(expected), frame, per_sec, now);
                (p.frame, p.rate, p.frame_at) = (frame, rate, Some(at));
            }
            Event::Finished { id, .. } | Event::Rejected { id, .. } if Some(id) == p.voice => {
                self.preview = None
            }
            _ => {}
        }
    }

    /// Stops a preview of a loop point that has played it.
    pub(super) fn end_loop_preview(&mut self, now: Instant) {
        let done = self.preview.as_ref().is_some_and(|p| match (p.started, p.stops_after) {
            (Some(started), Some(after)) => now.saturating_duration_since(started).as_secs_f64() >= after,
            _ => false,
        });
        if done {
            self.stop_preview();
        }
    }

    pub(super) fn stop_preview(&mut self) {
        let Some(voice) = self.preview.take().and_then(|p| p.voice) else { return };
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        if let Err(e) = engine.stop(voice) {
            self.notices.push(Notice::PreviewFailed { error: e.detail() });
        }
    }
}

/// Why a cue cannot be previewed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoPreview {
    /// Only sound cues can.
    NotSound,
    /// A sound cue without a file.
    Placeholder,
}

/// How a sound cue is heard in a preview: as in the show (its part of the
/// file, level with normalization and the show's limits, balance, speed and
/// pitch, its fade-in and end fade, its effects and their tail), without ducking, loops, the effects of its busses or
/// what other cues do to it. The host's preview plays it, and a remote device's (rendered
/// offline, `crates/jq-backend/src/remote/render.rs`), so both sound the same.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewSound {
    pub path: PathBuf,
    /// The cue, if it has parts: they arrange the file ([`PreviewSound::buffer`]).
    pub arranged: Option<Arc<SoundCue>>,
    /// Part of the cue in seconds, cue time; `end` `None` = to its end.
    pub start: f64,
    pub end: Option<f64>,
    /// Linear gain.
    pub gain: f32,
    pub pan: f32,
    /// File frames per output frame, and frequency factor.
    pub rate: f32,
    pub pitch: f32,
    /// Its fade-in and end fade in seconds (0: none), and their curves.
    pub fade_in: f64,
    pub end_fade: f64,
    pub fade_in_curve: Curve,
    pub end_fade_curve: Curve,
    /// Its chain of effects.
    pub effects: Vec<EffectParams>,
}

/// Seconds apart that still count as the same place in a preview: a position
/// given in seconds (rounded to the millisecond) lands on the cue's start or end.
const SAME_PLACE: f64 = 0.001;

impl PreviewSound {
    /// What the preview plays of `file`: the file, or the cue's arrangement of it.
    pub fn buffer(&self, file: Arc<AudioBuffer>) -> Arc<AudioBuffer> {
        match &self.arranged {
            Some(s) => parts::cue_buffer(s, file),
            None => file,
        }
    }

    /// About how many seconds its effects ring on after its end, until they are 60 dB quieter, at most
    /// [`jq_engine::LONGEST_TAIL`].
    pub fn tail(&self) -> f64 {
        effects::tail(&self.effects)
    }

    /// Whether a voice from frame `start` of a buffer at `rate` frames a
    /// second fades in: the cue has a fade-in and it starts at the cue's
    /// start or after it (in the fade-in, at its level there). One from
    /// before the cue's start plays what lies before it as it is.
    pub fn fades_in(&self, start: usize, rate: f64) -> bool {
        self.fade_in > 0.0 && start as f64 >= (self.start.max(0.0) - SAME_PLACE) * rate
    }

    /// The voice playing frames `start`–`end` of `buffer` into the stereo
    /// pair at `output_channel`; `frames` gives the output frames of a time.
    /// The cue's fade-in and end fade are heard as in the show, as part of
    /// the file: the fade-in if it starts at the cue's start or after it
    /// ([`PreviewSound::fades_in`]), the end fade if it ends at the cue's
    /// end; it blends out over [`END_BLEND`].
    pub fn voice(
        &self,
        buffer: Arc<AudioBuffer>,
        start: usize,
        end: usize,
        output_channel: usize,
        frames: impl Fn(Duration) -> u32,
    ) -> VoiceParams {
        let rate = buffer.sample_rate() as f64;
        let near = |frame: usize, secs: f64| (frame as f64 - secs * rate).abs() <= SAME_PLACE * rate;
        let fades_in = self.fades_in(start, rate);
        let at_end = match self.end {
            Some(secs) => {
                near(end, secs) || (end >= buffer.frames() && secs * rate >= buffer.frames() as f64)
            }
            None => end >= buffer.frames(),
        };
        let mut params = VoiceParams::new(buffer);
        (params.start, params.end) = (start, Some(end));
        (params.gain, params.pan) = (self.gain, self.pan);
        params.out = VoiceOut::Direct(output_channel);
        params.end_blend_frames = frames(END_BLEND);
        (params.fade_in_curve, params.end_fade_curve) = (self.fade_in_curve, self.end_fade_curve);
        if fades_in {
            params.fade_in_frames = frames(secs(self.fade_in));
            params.fade_in_at = frames_of(self.start, rate);
        }
        if at_end && self.end_fade > 0.0 {
            params.end_fade_frames = frames(secs(self.end_fade));
        }
        (params.rate, params.pitch) = (self.rate, self.pitch);
        params.effects = self.effects.clone();
        params
    }
}
