//! What keeps a sound from falling into a hole when echoes or a room take its place: they come later than what they are
//! made of and gather over time. So the signal itself stays until they are there, and gives way by just as much power as
//! they bring: like a sound and its echoes, the two do not add up wave by wave.
//!
//! An effect that is there from the start of a sound has nothing to fill: its pre-delay is meant to be heard. So has one
//! that was blended in once a silence has followed (`Unit::listen`).

use super::line::Glide;

/// How the echoes of an effect set in that begins in the middle of a sound.
#[derive(Clone, Copy)]
pub(super) struct Onset {
    /// Frames until the first comes.
    pub(super) first: u32,
    /// How much of what is missing then is still missing a frame later.
    pub(super) keep: f32,
}

pub(super) struct Fill {
    onset: Onset,
    /// Frames in which the effect takes in what it hears from silence up.
    rise: u32,
    heard: u32,
    /// What the echoes have not gathered yet, 1 … 0.
    left: f32,
    missing: f32,
    /// While the levels move, the power that both together are not to fall below.
    floor: Glide,
}

/// What the signal and its echoes at these levels are together.
fn power(dry: f32, wet: f32) -> f32 {
    dry * dry + wet * wet
}

/// As much missing is as good as none (−20 dB).
const NEARLY: f32 = 0.01;

impl Fill {
    /// With nothing to fill.
    pub(super) fn none() -> Self {
        Self {
            onset: Onset { first: 0, keep: 0.0 },
            rise: 0,
            heard: 0,
            left: 0.0,
            missing: 0.0,
            floor: Glide::at(0.0),
        }
    }

    pub(super) fn begin(&mut self, onset: Onset, rise: u32) {
        (self.onset, self.rise, self.heard) = (onset, rise, 0);
        (self.left, self.missing) = (1.0, 1.0);
    }

    /// Nothing of the effect is missing, and nothing sounds that would drop with what holds it up.
    pub(super) fn end(&mut self) {
        self.missing = 0.0;
        self.floor.finish();
    }

    /// Nothing is held up where the levels are at rest at `dry` and `wet`.
    pub(super) fn is_over(&self, dry: f32, wet: f32) -> bool {
        self.missing == 0.0 && self.floor.is_done() && self.floor.now() <= power(dry, wet) + 1e-6
    }

    /// The levels go from `dry` and `wet` to others: on the way they are never quieter together than at its quieter end.
    pub(super) fn cross(&mut self, dry: f32, wet: f32, to: [f32; 2], blend: u32) {
        let floor = self.floor.now();
        let least = power(dry, wet).max(floor).min(power(to[0], to[1]));
        // (Down only slowly, as what it holds up would drop.)
        self.floor.aim(least, if least < floor { blend } else { 0 });
    }

    /// The levels stay where they are.
    pub(super) fn stay(&mut self, blend: u32) {
        self.floor.aim(0.0, blend);
    }

    #[inline]
    fn pass(&mut self) {
        if self.missing == 0.0 {
            return;
        }
        self.heard += 1;
        if self.heard <= self.onset.first {
            return;
        }
        let risen = ((self.heard - self.onset.first) as f32 / self.rise.max(1) as f32).min(1.0);
        self.left *= self.onset.keep;
        let gathered = ((1.0 - self.left) / (1.0 - NEARLY)).min(1.0);
        self.missing = 1.0 - risen * risen * gathered;
    }

    /// The next frame's levels of the signal itself and of the effect, which are set to `dry` and `wet` where the effect
    /// is on altogether, for `share` of it (0 … 1).
    #[inline]
    pub(super) fn levels(&mut self, dry: f32, wet: f32, share: f32) -> (f32, f32) {
        self.pass();
        let (own, effect) = (dry * dry, wet * wet);
        // Never louder than it is without the effect.
        let filled = |power: f32| own.max(power.min(1.0));
        let own = filled(self.floor.next() - effect);
        let own = own.max((own + effect * self.missing).min(1.0));
        let share = if share >= 1.0 { 1.0 } else { (share * std::f32::consts::FRAC_PI_2).sin() };
        ((1.0 - share * share * (1.0 - own)).max(0.0).sqrt(), wet * share)
    }
}
