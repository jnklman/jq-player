//! How many cues may keep their pitch apart from their speed at once ([`Runner::set_stretchers`]). One too many plays with its
//! pitch following its speed, as it does when the engine has no stretcher left; it never waits.

use jq_engine::VoiceId;
use jq_show::CueId;

use super::Runner;
use crate::notice::{CueName, Notice};

impl Runner {
    /// At most `most` voices get a stretcher from now on; `None`: as many as the engine has ([`Runner::own_stretchers`]).
    /// For two computers that are to do the same though one can do more: whether a cue gets one is then told with the
    /// command that asks for it, and what starts by itself comes to the same on both.
    pub fn set_stretchers(&mut self, most: Option<usize>) {
        self.stretchers = most;
    }

    /// How many the engine has on this machine.
    pub fn own_stretchers(&self) -> usize {
        self.engine.config().stretchers
    }

    /// Whether a voice of `cue` that needs a stretcher gets one, beside `others` that are not among what plays yet.
    pub(super) fn has_stretcher(&mut self, cue: CueId, others: usize) -> bool {
        let Some(most) = self.stretchers else { return true };
        let taken = self.active.iter().filter(|a| a.stretched && !a.is_cut_off()).count();
        self.mirror.stretches(cue, taken + others < most)
    }

    /// The pitch the voice gets that is to be played at `rate` and `pitch`: that of the rate if there is no stretcher for
    /// it.
    pub(super) fn pitch_for(&mut self, voice: VoiceId, rate: f32, pitch: f32) -> f32 {
        let wants = |a: &&super::Active| a.voice == voice && !a.stretched;
        // (A fast-forward leaves it to `place`.)
        let of = self.active.iter().find(wants).filter(|_| pitch != rate && self.forward.is_none());
        let Some(cue) = of.map(|a| a.cue) else { return pitch };
        let allowed = self.has_stretcher(cue, 0);
        if let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) {
            a.stretched = allowed;
            a.unstretched = !allowed || (a.unstretched && self.stretchers.is_none());
        }
        if allowed {
            return pitch;
        }
        self.tell_unstretched(cue);
        rate
    }

    pub(super) fn tell_unstretched(&mut self, cue: CueId) {
        if let Some(cue) = self.show.cue(cue) {
            self.notices.push(Notice::TooManyStretchers { cue: CueName::of(&self.show, cue) });
        }
    }
}
