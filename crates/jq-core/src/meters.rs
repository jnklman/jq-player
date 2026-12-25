//! The peaks of the busses, of the live inputs, of the device's channels and of what cues duck by, and what compressors
//! and limiters take away, on their way from the engine to the frontend, by the bus, input or cue and not by the
//! engine's slot, which can go from one to another.

use jq_show::{CueId, EffectId};

/// What is metered.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MeterOf {
    /// A bus (its id), behind its fader and mute.
    Bus(String),
    /// A channel of the audio device (from 1), as it goes out: behind the matrix, with the preview on it.
    Channel(usize),
    /// A live input (its id), as it comes in: behind its gain, whether or not a cue plays it.
    Input(String),
    /// A running cue that ducks the others only while it sounds: the level compared with its threshold
    /// ([`jq_show::DuckKey`]), behind the low cut.
    Key(CueId),
    /// An effect of a cue that plays, rings on or is previewed (of several voices the latest): not a level but what
    /// it takes away, in dB above 0 ([`MeterOf::is_reduction`]).
    CueEffect(CueId, EffectId),
    /// The same of an effect of a bus (its id).
    BusEffect(String, EffectId),
}

impl MeterOf {
    /// It tells dB taken away, for both sides the same, in place of a sample's level.
    pub fn is_reduction(&self) -> bool {
        matches!(self, Self::CueEffect(..) | Self::BusEffect(..))
    }
}

/// The loudest sample of each side (linear, 1 = full scale, can be above) since the last one; a channel, a key
/// and a reduction (in dB) have the same for both. What falls silent, or is gone, sends 0 once; while nothing comes
/// the meter stays as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelMeter {
    pub of: MeterOf,
    pub left: f32,
    pub right: f32,
    /// Of a key: the cue lowers the others now, also while it is silent within the hold.
    pub down: bool,
}

struct Meter {
    of: MeterOf,
    /// The loudest not taken yet.
    peak: Option<[f32; 2]>,
    /// Silent since then.
    silent: bool,
    /// What was taken last was a signal, so its end has to follow.
    shown: bool,
    /// See [`LevelMeter::down`]; and as it was when taken last.
    down: bool,
    shown_down: bool,
}

impl Meter {
    /// Nothing more to say.
    fn is_over(&self) -> bool {
        self.peak.is_none() && !self.shown && !self.down && !self.shown_down
    }
}

/// The peaks until they are taken ([`Meters::take`]), and which meters are up. The frontend's mailbox keeps them in
/// one as well, for a UI slower than the reports.
#[derive(Default)]
pub struct Meters(Vec<Meter>);

impl Meters {
    /// A report of the engine of a bus or channel (see [`Meters::add_meter`]).
    pub fn add(&mut self, of: &MeterOf, [left, right]: [f32; 2]) {
        self.add_meter(&LevelMeter { of: of.clone(), left, right, down: false });
    }

    /// A report. What is not taken yet keeps the louder of both; a signal's end is told after its peak.
    pub fn add_meter(&mut self, LevelMeter { of, left, right, down }: &LevelMeter) {
        let (left, right, down) = (*left, *right, *down);
        let known = self.0.iter().position(|meter| meter.of == *of);
        let sounds = left > 0.0 || right > 0.0;
        let meter = match known {
            Some(i) => &mut self.0[i],
            None if !sounds && !down => return,
            None => {
                self.0.push(Meter {
                    of: of.clone(),
                    peak: None,
                    silent: false,
                    shown: false,
                    down: false,
                    shown_down: false,
                });
                self.0.last_mut().expect("just added")
            }
        };
        meter.down = down;
        // Told once: a key stays down in silence for its hold.
        let news = meter.peak.is_some() || meter.shown || meter.down != meter.shown_down;
        meter.silent = !sounds && (meter.silent || news);
        if sounds {
            let [l, r] = meter.peak.unwrap_or_default();
            meter.peak = Some([l.max(left), r.max(right)]);
        }
    }

    /// What `keep` refuses is gone: its meters go to 0.
    pub fn retain(&mut self, keep: impl Fn(&MeterOf) -> bool) {
        for meter in self.0.iter_mut().filter(|meter| !keep(&meter.of)) {
            (meter.peak, meter.silent, meter.down) = (None, true, false);
        }
        self.0.retain(|meter| !meter.is_over());
    }

    /// Whether [`Meters::take`] gives something.
    pub fn is_due(&self) -> bool {
        self.0.iter().any(|meter| meter.peak.is_some() || meter.silent)
    }

    /// Whether a meter is up, or will be: its end is still to come.
    pub(crate) fn is_up(&self) -> bool {
        !self.0.is_empty()
    }

    /// What is new since the last call.
    pub fn take(&mut self) -> Vec<LevelMeter> {
        let mut taken = Vec::new();
        for meter in &mut self.0 {
            let peak = match meter.peak.take() {
                Some(peak) => {
                    meter.shown = true;
                    peak
                }
                None if meter.silent => {
                    (meter.silent, meter.shown) = (false, false);
                    [0.0; 2]
                }
                None => continue,
            };
            meter.shown_down = meter.down;
            taken.push(LevelMeter { of: meter.of.clone(), left: peak[0], right: peak[1], down: meter.down });
        }
        self.0.retain(|meter| !meter.is_over());
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_bus(id: &str) -> MeterOf {
        MeterOf::Bus(id.to_owned())
    }

    fn taken(meters: &mut Meters) -> Vec<(MeterOf, f32, f32)> {
        meters.take().into_iter().map(|m| (m.of, m.left, m.right)).collect()
    }

    fn of(bus: &str, left: f32, right: f32) -> (MeterOf, f32, f32) {
        (a_bus(bus), left, right)
    }

    #[test]
    fn peaks_are_merged_and_the_end_follows_them() {
        let mut meters = Meters::default();
        meters.add(&a_bus("a"), [0.0; 2]);
        assert!(!meters.is_due() && !meters.is_up(), "silent all along");
        meters.add(&a_bus("a"), [0.5, 0.1]);
        meters.add(&a_bus("b"), [0.2, 0.2]);
        meters.add(&a_bus("a"), [0.3, 0.4]);
        meters.add(&a_bus("a"), [0.0; 2]);
        assert_eq!(taken(&mut meters), [of("a", 0.5, 0.4), of("b", 0.2, 0.2)]);
        assert!(meters.is_due(), "the end of a");
        assert_eq!(taken(&mut meters), [of("a", 0.0, 0.0)]);
        assert!(!meters.is_due() && meters.is_up(), "b is still up");
        assert_eq!(taken(&mut meters), []);
        // An end taken back by a new signal before it was told.
        meters.add(&a_bus("b"), [0.0; 2]);
        meters.add(&a_bus("b"), [0.0, 0.7]);
        assert_eq!(taken(&mut meters), [of("b", 0.0, 0.7)]);
        assert!(!meters.is_due());
    }

    #[test]
    fn a_key_stays_up_in_silence_while_it_is_down() {
        let mut meters = Meters::default();
        let key = MeterOf::Key(CueId::new());
        let mut told = |peak: f32, down: bool| {
            meters.add_meter(&LevelMeter { of: key.clone(), left: peak, right: peak, down });
            let taken = meters.take().into_iter().map(|m| (m.left, m.down)).collect::<Vec<_>>();
            (taken, meters.is_up())
        };
        assert_eq!(told(0.0, false), (vec![], false));
        assert_eq!(told(0.5, false), (vec![(0.5, false)], true));
        assert_eq!(told(0.5, true), (vec![(0.5, true)], true));
        assert_eq!(told(0.0, true), (vec![(0.0, true)], true));
        assert_eq!(told(0.0, true), (vec![], true), "told already");
        assert_eq!(told(0.0, false), (vec![(0.0, false)], false));
        // Gone while it is down.
        assert_eq!(told(0.0, true).0, [(0.0, true)]);
        meters.retain(|_| false);
        assert_eq!(meters.take().iter().map(|m| (m.left, m.down)).collect::<Vec<_>>(), [(0.0, false)]);
        assert!(!meters.is_up());
    }

    #[test]
    fn a_bus_that_is_gone_leaves_no_meter_up() {
        let mut meters = Meters::default();
        meters.add(&a_bus("a"), [0.5; 2]);
        meters.add(&a_bus("b"), [0.5; 2]);
        meters.retain(|of| *of != a_bus("b"));
        assert_eq!(taken(&mut meters), [of("a", 0.5, 0.5)], "b was never shown");
        meters.add(&a_bus("a"), [0.6; 2]);
        meters.retain(|_| false);
        assert_eq!(taken(&mut meters), [of("a", 0.0, 0.0)], "at once, not after its peak");
        assert!(!meters.is_up());
    }
}
