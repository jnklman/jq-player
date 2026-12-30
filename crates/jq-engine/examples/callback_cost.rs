//! How long the audio callback takes with many effects, and when everything about them changes in one callback, against
//! the time there is for it. Run it with `cargo run --release -p jq-engine --example callback_cost [frames] [rate]`.
//!
//! Every case is played several times from the start, with the same input. "worst" is the slowest callback of all, "own"
//! the slowest if of each callback only its quickest pass counts: what the engine itself takes long for is slow in every
//! pass, what the system does to the thread (another program on the core or its other half, a slow core, a lower clock) in
//! one of them. On Linux it also says of the worst one how long the thread really ran, how often it was interrupted,
//! how many pages of memory it touched first and on which core it was; "plain arithmetic" is there to compare.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Band, BandShape, Controller, Curve, DetectorSettings, DuckSettings, EffectId, EffectKind,
    EffectParams, EffectSettings, EffectTarget, EngineConfig, FULL_BIT_DEPTH, FULL_SAMPLE_RATE, GateMode,
    Key, LoopRegion, MAX_DUCKS, Matrix, Mixer, Sends, StereoChoices, StereoSource, Trigger, VoiceId,
    VoiceOut, VoiceParams, engine, reverb_cost,
};

const VOICES: usize = 64;
const BUSSES: usize = 8;

fn eq(gain_db: f32) -> EffectSettings {
    let band = |i: usize| Band { shape: BandShape::Bell, freq: 60.0 * 2f32.powi(i as i32), gain_db, q: 1.0 };
    EffectKind::Eq(std::array::from_fn(|i| Some(band(i)))).into()
}

fn delay(time: f32) -> EffectSettings {
    EffectKind::Delay { time, feedback: 0.6, high_cut: 5000.0, ping_pong: true }.mixed(1.0, 0.8)
}

const REVERB: EffectSettings = EffectKind::Reverb {
    decay: 3.0,
    pre_delay: 0.05,
    size: 0.7,
    damping: 0.6,
    low_cut: 100.0,
    high_cut: 9000.0,
}
.mixed(1.0, 0.8);
const COMPRESSOR: EffectSettings = EffectKind::Compressor {
    threshold_db: -30.0,
    ratio: 4.0,
    knee_db: 6.0,
    attack: 0.01,
    release: 0.2,
    gain_db: 4.0,
    detector: DetectorSettings::WHOLE,
}
.mixed(0.0, 1.0);
/// The compressor going by a bus, with both cuts.
const KEYED: EffectSettings = EffectKind::Compressor {
    threshold_db: -30.0,
    ratio: 4.0,
    knee_db: 6.0,
    attack: 0.01,
    release: 0.2,
    gain_db: 4.0,
    detector: DetectorSettings { low_cut: 150.0, high_cut: 6000.0, key: Key::Bus(1) },
}
.mixed(0.0, 1.0);
const GATE: EffectSettings = EffectKind::Gate {
    mode: GateMode::Gate,
    threshold_db: -30.0,
    range_db: -30.0,
    attack: 0.002,
    hold: 0.1,
    release: 0.25,
    detector: DetectorSettings::WHOLE,
}
.mixed(0.0, 1.0);
/// Hears all, and is on its way most of the time.
const EXPANDER: EffectSettings = EffectKind::Gate {
    mode: GateMode::Expander(3),
    threshold_db: -10.0,
    range_db: -60.0,
    attack: 0.002,
    hold: 0.01,
    release: 0.25,
    detector: DetectorSettings::WHOLE,
}
.mixed(0.0, 1.0);
/// Mostly closed, and with both cuts.
const KEYED_GATE: EffectSettings = EffectKind::Gate {
    mode: GateMode::Gate,
    threshold_db: 0.0,
    range_db: -80.0,
    attack: 0.002,
    hold: 0.1,
    release: 0.25,
    detector: DetectorSettings { low_cut: 150.0, high_cut: 6000.0, key: Key::Bus(1) },
}
.mixed(0.0, 1.0);
const LOFI: EffectSettings = lofi(FULL_BIT_DEPTH, FULL_SAMPLE_RATE);
const LIMITER: EffectSettings = EffectKind::Limiter { ceiling_db: -6.0, release: 0.1 }.mixed(0.0, 1.0);

/// All it can do, inverted, swapped and wider.
const STEREO: EffectSettings = EffectKind::Stereo {
    width: 1.5,
    choices: StereoChoices { source: StereoSource::Both, swap: true, invert: [true, false] },
}
.mixed(0.0, 1.0);

const fn lofi(bit_depth: f32, sample_rate: f32) -> EffectSettings {
    EffectKind::Lofi { drive: 0.5, bit_depth, sample_rate, noise: 0.3, crackle: 0.5 }.mixed(0.0, 1.0)
}

fn chain(settings: &[EffectSettings]) -> Vec<EffectParams> {
    let effect = |(i, settings): (usize, &EffectSettings)| EffectParams {
        id: EffectId(i as u64),
        on: true,
        settings: *settings,
    };
    settings.iter().enumerate().map(effect).collect()
}

struct Desk {
    controller: Controller,
    mixer: Mixer,
    out: Vec<f32>,
    voices: Vec<VoiceId>,
}

impl Desk {
    /// Many voices on a few busses, `reverbs` of them with one, all with `effects`.
    fn new(rate: u32, frames: usize, effects: &[EffectSettings], reverbs: usize) -> Self {
        let config = EngineConfig { max_voices: VOICES, ..EngineConfig::new(rate, 2) };
        let (mut controller, mixer) = engine(config);
        controller.set_matrix(Matrix::new((0..BUSSES).flat_map(|slot| Matrix::pair(slot, 0))));
        let samples = (0..rate as usize * 20).map(|i| (i as f32 * 0.031).sin() * 0.3).collect();
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(rate, samples));
        let voices = (0..VOICES)
            .map(|i| {
                let mut own = effects.to_vec();
                if i < reverbs {
                    own.push(REVERB);
                }
                let out = VoiceOut::Busses(Sends::to(i % BUSSES, 0.1));
                controller
                    .play(VoiceParams { effects: chain(&own), out, ..VoiceParams::new(buffer.clone()) })
                    .unwrap()
            })
            .collect();
        let mut desk = Self { controller, mixer, out: vec![0.0; frames * 2], voices };
        desk.run(2000);
        desk
    }

    fn callback(&mut self) -> Taken {
        Taken::by(|| self.mixer.process(&mut self.out))
    }

    fn run(&mut self, callbacks: usize) -> Vec<Taken> {
        let taken = (0..callbacks).map(|i| {
            let taken = self.callback();
            if i % 4 == 0 {
                self.controller.poll_events().for_each(drop);
            }
            taken
        });
        taken.collect()
    }

    /// The callback that carries out what `change` asks for, and those after it.
    fn change(name: &str, slot: Duration, make: impl Fn() -> Self, change: impl Fn(&mut Self)) {
        let passes = (0..12).map(|_| {
            let mut desk = make();
            change(&mut desk);
            (vec![desk.callback()], desk.run(200))
        });
        let (at, after): (Vec<_>, Vec<_>) = passes.unzip();
        show(name, slot, &at);
        show("    the callbacks after it", slot, &after);
    }
}

/// What a callback took.
#[derive(Clone, Copy)]
struct Taken {
    time: Duration,
    used: Used,
}

impl Taken {
    fn by(callback: impl FnOnce()) -> Self {
        let before = Used::now();
        let start = Instant::now();
        callback();
        let time = start.elapsed();
        Self { time, used: Used::now().since(before) }
    }
}

/// What the system counts for this thread.
#[derive(Clone, Copy, Default)]
struct Used {
    cpu: Duration,
    faults: i64,
    switches: i64,
    core: i32,
}

impl Used {
    #[cfg(target_os = "linux")]
    fn now() -> Self {
        // SAFETY: both only fill in the structures given, for which zeros are valid.
        let (usage, time) = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            let mut time: libc::timespec = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_THREAD, &mut usage);
            libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time);
            (usage, time)
        };
        Self {
            cpu: Duration::new(time.tv_sec as u64, time.tv_nsec as u32),
            faults: usage.ru_minflt + usage.ru_majflt,
            switches: usage.ru_nvcsw + usage.ru_nivcsw,
            // SAFETY: it takes nothing and only reads.
            core: unsafe { libc::sched_getcpu() },
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn now() -> Self {
        Self::default()
    }

    fn since(self, before: Self) -> Self {
        Self {
            cpu: self.cpu.saturating_sub(before.cpu),
            faults: self.faults - before.faults,
            switches: self.switches - before.switches,
            core: self.core,
        }
    }
}

/// Shows what the same callbacks took in each of `passes`.
fn show(name: &str, slot: Duration, passes: &[Vec<Taken>]) {
    let share = |time: Duration| time.as_secs_f64() / slot.as_secs_f64() * 100.0;
    let mut all: Vec<Taken> = passes.iter().flatten().copied().collect();
    all.sort_unstable_by_key(|taken| taken.time);
    let (median, worst) = (all[all.len() / 2].time, all[all.len() - 1]);
    let quickest = |i: usize| passes.iter().map(|pass| pass[i].time).min();
    let own = (0..passes[0].len()).filter_map(quickest).max().unwrap_or_default();
    let line = format!(
        "{name:44} median {:7.1} µs ({:5.1} %)   own {:5.1} %   worst {:5.1} %",
        median.as_secs_f64() * 1e6,
        share(median),
        share(own),
        share(worst.time),
    );
    if cfg!(target_os = "linux") {
        let Used { cpu, faults, switches, core } = worst.used;
        println!(
            "{line} (ran {:5.1} %, interrupted {switches}, new pages {faults}, core {core})",
            share(cpu)
        );
    } else {
        println!("{line}");
    }
}

/// Arithmetic without any memory, for as long as `share` of `slot` on a quiet core.
fn arithmetic(slot: Duration, share: f64) -> impl Fn() {
    let turn = |rounds: u64| {
        let mut value = black_box(0.5f64);
        (0..rounds).for_each(|_| value = value * 0.999 + 0.1);
        black_box(value);
    };
    let rounds = 1_000_000;
    let quickest = (0..20).map(|_| Taken::by(|| turn(rounds)).time).min().unwrap_or_default();
    let rounds = (rounds as f64 * share * slot.as_secs_f64() / quickest.as_secs_f64()) as u64;
    move || turn(rounds)
}

/// How often each case is played, and how many callbacks of it.
const PASSES: usize = 4;
const CALLBACKS: usize = 5000;

fn passes(play: impl Fn() -> Vec<Taken>) -> Vec<Vec<Taken>> {
    (0..PASSES).map(|_| play()).collect()
}

fn main() {
    let mut given = std::env::args().skip(1).map(|number| number.parse::<u32>().expect("a number"));
    let frames = given.next().unwrap_or(64) as usize;
    let rate = given.next().unwrap_or(48_000);
    let cost = reverb_cost(rate);
    // As many as the program lets cues have (jq-core's budget).
    let reverbs = ((0.15 / cost) as usize).min(VOICES);
    let slot = Duration::from_secs_f64(frames as f64 / f64::from(rate));
    let micros = slot.as_secs_f64() * 1e6;
    println!("{frames} frames at {rate} Hz: {micros:.0} µs; a reverb {:.2} %, {reverbs} fit", cost * 100.0);

    let plain = arithmetic(slot, 0.35);
    show("plain arithmetic", slot, &passes(|| (0..CALLBACKS).map(|_| Taken::by(&plain)).collect()));

    let some = [eq(6.0), delay(0.4), COMPRESSOR, LIMITER];
    for (name, effects, reverbs) in [
        ("64 voices without effects", &some[..0], 0),
        ("... with an equalizer of 8 bands", &some[..1], 0),
        ("... with a compressor", &[COMPRESSOR][..], 0),
        ("... with a compressor keyed by a bus", &[KEYED][..], 0),
        ("... with a gate", &[GATE][..], 0),
        ("... with an expander", &[EXPANDER][..], 0),
        ("... with a gate keyed by a bus", &[KEYED_GATE][..], 0),
        ("... with a stereo", &[STEREO][..], 0),
        ("... with a Lo-Fi", &[LOFI][..], 0),
        ("... with a Lo-Fi of 8 bits", &[lofi(8.0, FULL_SAMPLE_RATE)][..], 0),
        ("... with a Lo-Fi of 8 kHz and 8 bits", &[lofi(8.0, 8000.0)][..], 0),
        ("... with a Lo-Fi of 32 kHz and 8 bits", &[lofi(8.0, 32_000.0)][..], 0),
        ("... with eq, delay, compressor, limiter", &some[..], 0),
        ("... and as many reverbs as fit", &some[..], reverbs),
    ] {
        show(name, slot, &passes(|| Desk::new(rate, frames, effects, reverbs).run(CALLBACKS)));
    }

    let ducking = || {
        let mut desk = Desk::new(rate, frames, &[], 0);
        for (slot, &voice) in desk.voices.iter().enumerate().take(MAX_DUCKS) {
            let settings = DuckSettings {
                gain: 0.5,
                threshold: 0.1,
                release_threshold: 0.05,
                hold_frames: 4800,
                attack_frames: 480,
                attack_curve: Curve::S,
                release_frames: 4800,
                release_curve: Curve::S,
                low_cut: true,
            };
            desk.controller.set_duck_slot(slot, settings).unwrap();
            desk.controller.set_duck_links(voice, 1 << slot, 0).unwrap();
        }
        desk.run(CALLBACKS)
    };
    show("... without effects, each ducking by its level", slot, &passes(ducking));

    // Short loops with a trigger every 10 ms, and nothing else to do.
    let triggered = |every: Option<usize>| {
        let mut desk = Desk::new(rate, frames, &[], 0);
        desk.controller.stop_all().unwrap();
        desk.run(100);
        let samples = (0..rate as usize * 2).map(|i| (i as f32 * 0.031).sin() * 0.3).collect();
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(rate, samples));
        for i in 0..VOICES {
            let mut p = VoiceParams::new(buffer.clone());
            p.out = VoiceOut::Busses(Sends::to(i % BUSSES, 0.1));
            p.loops = [LoopRegion { start: 0, end: rate as usize / 2, repeats: None, delay: 0 }].into();
            p.triggers = every.map_or(Vec::new(), |every| {
                (0..rate as usize / 2).step_by(every).map(Trigger::new).collect()
            });
            desk.controller.play(p).unwrap();
        }
        desk.run(100);
        desk.run(CALLBACKS)
    };
    show("... without effects, in loops", slot, &passes(|| triggered(None)));
    let every = rate as usize / 100;
    show("... without effects, a trigger every 10 ms", slot, &passes(|| triggered(Some(every))));

    // As the second of two computers has them that play the same.
    let corrected = |over: bool| {
        let mut desk = Desk::new(rate, frames, &[], 0);
        let correct = |desk: &mut Desk, share| {
            for voice in desk.voices.clone() {
                desk.controller.set_correction(voice, share, Duration::from_millis(100)).unwrap();
            }
        };
        correct(&mut desk, 0.0015);
        desk.run(1000);
        if over {
            correct(&mut desk, 0.0);
            desk.run(1000);
        }
        desk.run(CALLBACKS)
    };
    show("... without effects, following another clock", slot, &passes(|| corrected(false)));
    show("... without effects, no longer following it", slot, &passes(|| corrected(true)));

    // As the program does with the effects of the chain that is open.
    let looked_at = || {
        let mut desk = Desk::new(rate, frames, &some, 0);
        let looked_at = EffectTarget::Voice(desk.voices[0]);
        let mut readers: Vec<_> = (0..some.len() as u64)
            .map(|id| desk.controller.tap_effect(looked_at, EffectId(id)).unwrap().unwrap())
            .collect();
        let mut taken = Vec::new();
        for _ in 0..CALLBACKS / 100 {
            taken.extend(desk.run(100));
            readers.iter_mut().for_each(|reader| reader.read(|_| ()));
        }
        taken
    };
    show("... without reverbs, one chain looked at", slot, &passes(looked_at));

    let make = || Desk::new(rate, frames, &some, reverbs);
    let set_all = |desk: &mut Desk, effects: &[EffectSettings]| {
        for (i, voice) in desk.voices.clone().into_iter().enumerate() {
            let mut own = effects.to_vec();
            if i < reverbs {
                own.push(REVERB);
            }
            desk.controller.set_effects(EffectTarget::Voice(voice), &chain(&own)).unwrap();
        }
    };
    Desk::change("all delays 0.4 -> 4 s at once", slot, make, |desk| {
        set_all(desk, &[eq(6.0), delay(4.0), COMPRESSOR, LIMITER]);
    });
    Desk::change("all chains turned round at once", slot, make, |desk| {
        for voice in desk.voices.clone() {
            let mut turned = chain(&some);
            turned.reverse();
            desk.controller.set_effects(EffectTarget::Voice(voice), &turned).unwrap();
        }
    });
    Desk::change("all effects taken out at once", slot, make, |desk| {
        for voice in desk.voices.clone() {
            desk.controller.set_effects(EffectTarget::Voice(voice), &[]).unwrap();
        }
    });
    Desk::change("all values changed at once", slot, make, |desk| {
        set_all(desk, &[eq(-6.0), delay(0.3), COMPRESSOR, LIMITER]);
    });
    Desk::change("STOP ALL", slot, make, |desk| desk.controller.stop_all().unwrap());
    Desk::change("a fade of all", slot, make, |desk| {
        desk.controller.fade_all(Duration::from_millis(100), Curve::S).unwrap();
    });
}
