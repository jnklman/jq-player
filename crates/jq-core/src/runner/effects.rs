//! The effects of running cues, and what rings on of them: a cue is over when what it plays is, whether or not the
//! tail of its effects is still heard. What follows it starts then, as without effects, and its voice goes on as one of
//! the runner's `tails`. Those obey stops, fades and pauses of their cue, volume, pan and reset cues, ducks and edits,
//! but no question of what runs or takes its time counts them.

use std::time::{Duration, Instant};

use jq_engine::{Curve, EffectParams, EffectTarget, Held, VoiceId, gain_to_db};
use jq_show::{CueId, Show};

use super::Runner;
use super::active::{Active, FadeLeft, Way};
use super::ducks::ROOM_KEPT;
use super::state::TailState;
use crate::ducks::Way as DuckWay;
use crate::effects::{self, Budget, params};
use crate::notice::{CueName, Notice};

impl Runner {
    /// What the voice `self.active[i]` plays is over, and with it its cue or item: what waits for that starts. With
    /// `rings` the tail of its effects goes on.
    pub(super) fn end_source(&mut self, i: usize, rings: bool, now: Instant) {
        let mut a = self.active.remove(i);
        let ended = a.end();
        if rings {
            a.rings = true;
            let fed = a.ducked.feeds != 0;
            self.tails.push(a);
            if fed {
                // Its tail lowers nothing.
                self.sync_ducks(DuckWay::SMOOTH);
            }
        }
        self.note_in_groups(ended.cue, now);
        self.follow_ended(&ended, now);
        if let Some((step, carry)) = ended.next {
            self.next_item(ended.cue, step, carry, now, ended.go);
        }
    }

    /// The tail of `voice` is over, if it was one.
    pub(super) fn end_tail(&mut self, voice: VoiceId) {
        self.tails.retain(|a| a.voice != voice);
    }

    /// Ends these tails at once.
    pub(super) fn stop_tails(&mut self, which: impl Fn(&Active) -> bool) {
        let ended = self.tails.iter_mut().filter(|a| which(a) && !a.is_cut_off());
        let voices: Vec<VoiceId> = ended
            .map(|a| {
                a.cut_off();
                a.voice
            })
            .collect();
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.stop(v));
        }
    }

    /// Fades these tails out over the time `over` gives; one on its way out already keeps its fade.
    pub(super) fn fade_tails(
        &mut self,
        which: impl Fn(&Active) -> bool,
        over: impl Fn(&Active) -> Duration,
        curve: Curve,
        now: Instant,
    ) {
        let fading = self.tails.iter_mut().filter(|a| which(a) && !a.stopping);
        let voices: Vec<(VoiceId, Duration)> = fading
            .map(|a| {
                let fade = over(a);
                a.fade_to_stop(fade, now);
                (a.voice, fade)
            })
            .collect();
        for (v, fade) in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, fade, curve));
        }
    }

    /// [`Runner::set_paused`], also of what rings on of these cues.
    pub(super) fn pause(&mut self, ids: Option<&[CueId]>, pause: bool, now: Instant) {
        self.set_paused(ids, pause, now);
        self.pause_tails(|a| ids.is_none_or(|ids| ids.contains(&a.cue)), pause, now);
    }

    /// Pauses or resumes these tails.
    pub(super) fn pause_tails(&mut self, which: impl Fn(&Active) -> bool, pause: bool, now: Instant) {
        let hit = self.tails.iter_mut().filter(|a| which(a) && a.paused_at.is_some() != pause);
        let voices: Vec<VoiceId> = hit
            .map(|a| {
                a.paused_at = pause.then_some(now);
                if let Some(left) = &mut a.fade_left {
                    left.hold(pause, now);
                }
                for way in &mut a.send_ways {
                    if let Way::Moves(left) = &mut way.way {
                        left.hold(pause, now);
                    }
                }
                a.voice
            })
            .collect();
        for v in voices {
            self.send(|e| if pause { e.pause(v) } else { e.resume(v) });
        }
    }

    /// Whether toggling the pause of the cues `ids` (`None` = all) pauses them: if anything of them plays. What only
    /// rings on decides where nothing else runs.
    pub(super) fn toggle_pauses(&self, ids: Option<&[CueId]>) -> bool {
        let hit = |a: &&Active| ids.is_none_or(|ids| ids.contains(&a.cue));
        self.is_playing(ids)
            || (!self.is_paused(ids) && self.tails.iter().filter(hit).any(|a| a.paused_at.is_none()))
    }

    /// Lets the running cues, and what rings on of others, have the effects the show gives them now. One that is
    /// deleted keeps those it has. What there is no room for is sent by the next [`Runner::tick`].
    pub(super) fn sync_effects(&mut self) {
        // (What a fast-forward leaves gets them in `hand_over`.)
        if self.forward.is_some() {
            return;
        }
        let known = std::mem::take(&mut self.effects_behind);
        let mut failed = None;
        let mut waits = false;
        let (budget, mut reverbs) = (self.reverb_budget(), self.reverbs_running());
        let mut refused = Vec::new();
        for a in self.active.iter_mut().chain(&mut self.tails).filter(|a| !a.is_cut_off()) {
            let Some(mut wanted) = chain_of(&self.show, a.cue) else { continue };
            let others = reverbs - effects::reverbs(&a.effects);
            let dry = budget.fit(&mut wanted, &a.effects, &a.dry, others);
            let newly_dry = dry.iter().any(|id| !a.dry.contains(id)).then_some((a.cue, a.voice));
            if wanted == a.effects {
                a.dry = dry;
                refused.extend(newly_dry);
                continue;
            }
            if self.engine.room() < ROOM_KEPT {
                waits = true;
                break;
            }
            match self.engine.set_effects(EffectTarget::Voice(a.voice), &wanted) {
                Ok(()) => {
                    reverbs = others + effects::reverbs(&wanted);
                    refused.extend(newly_dry);
                    (a.effects, a.dry) = (wanted, dry);
                }
                Err(e) => failed = Some(e),
            }
        }
        // Told once; [`Runner::tick`] tries again.
        self.effects_behind = waits || failed.is_some();
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
        for (cue, voice) in refused {
            self.tell_dry_reverbs(cue, voice);
        }
    }

    pub(super) fn reverb_budget(&self) -> Budget {
        Budget { cost: self.engine.config().reverb_cost }
    }

    /// The reverbs of all cues that are heard. (What is cut off has only its last moment.)
    pub(super) fn reverbs_running(&self) -> usize {
        let heard = self.active.iter().chain(&self.tails).filter(|a| !a.is_cut_off());
        heard.map(|a| effects::reverbs(&a.effects)).sum()
    }

    /// Tells that `voice` of cue `id` plays without a reverb there was no room for, if so.
    pub(super) fn tell_dry_reverbs(&mut self, id: CueId, voice: VoiceId) {
        let mut voices = self.active.iter().chain(&self.tails);
        if voices.any(|a| a.voice == voice && !a.dry.is_empty())
            && let Some(cue) = self.show.cue(id)
        {
            self.notices.push(Notice::TooManyReverbs { cue: CueName::of(cue) });
        }
    }

    /// What rings on, each cue once.
    pub(super) fn tail_states(&self, now: Instant) -> Vec<TailState> {
        let mut states: Vec<TailState> = Vec::new();
        for a in self.tails.iter().filter(|a| !a.is_cut_off()) {
            let left = |left: FadeLeft| left.at(now).as_secs_f64();
            let state = TailState {
                cue: a.cue,
                level_db: gain_to_db(a.gain),
                paused: a.paused_at.is_some(),
                fading_out: a.fade_left.map(left),
            };
            match states.iter_mut().find(|other| other.cue == a.cue) {
                Some(other) => {
                    other.level_db = other.level_db.max(state.level_db);
                    other.paused &= state.paused;
                    other.fading_out = other.fading_out.zip(state.fading_out).map(|(a, b)| a.max(b));
                }
                None => states.push(state),
            }
        }
        states
    }
}

/// The chain the show gives cue `id`, as the engine takes it; `None` without the cue.
fn chain_of(show: &Show, id: CueId) -> Option<Vec<EffectParams>> {
    show.cue(id).map(|cue| cue.kind.effects().map_or_else(Vec::new, params))
}
