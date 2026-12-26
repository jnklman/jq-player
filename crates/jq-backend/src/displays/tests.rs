//! The displays on what a real engine plays, a look every thirtieth of a second.

use std::sync::Mutex;

use jq_engine::{
    AudioBuffer, Band, BandShape, Controller, DetectorSettings, EffectId, EffectKind, EffectParams,
    EffectSettings, EffectTarget, EngineConfig, Mixer, VoiceParams, engine,
};
use jq_show::{CueId, EqBand, Equalizer};

use super::*;

const LOOK: Duration = Duration::from_micros(33_333);

fn a_key() -> MeterOf {
    MeterOf::CueEffect(CueId::new(), jq_show::EffectId::new())
}

/// A playing effect, with a desk that looks at it.
struct Rig {
    controller: Controller,
    mixer: Mixer,
    target: EffectTarget,
    desk: Desk,
    of: MeterOf,
    rate: u32,
}

impl Rig {
    fn new(rate: u32, samples: Vec<f32>, settings: EffectSettings, kind: EffectType) -> Self {
        let (mut controller, mixer) = engine(EngineConfig::new(rate, 2));
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(rate, samples));
        let effects = vec![EffectParams { id: EffectId(1), on: true, settings }];
        let voice = controller.play(VoiceParams { effects, ..VoiceParams::new(buffer) }).unwrap();
        let (target, mut desk, of) = (EffectTarget::Voice(voice), Desk::default(), a_key());
        let reader = controller.tap_effect(target, EffectId(1)).unwrap().unwrap();
        desk.take(EffectTap { of: of.clone(), kind, reader });
        Self { controller, mixer, target, desk, of, rate }
    }

    /// Plays on for the time of a look.
    fn play(&mut self) {
        let mut out = vec![0.0; self.rate as usize / 30 * 2];
        out.chunks_mut(512).for_each(|part| self.mixer.process(part));
        self.controller.poll_events().for_each(drop);
    }

    /// Plays on and looks; what is shown last, if that is anything.
    fn run(&mut self, looks: usize) -> Option<Shown> {
        let mut last = None;
        for _ in 0..looks {
            self.play();
            for display in self.desk.look(LOOK) {
                assert_eq!(display.of, self.of);
                last = Some(display.shown);
            }
        }
        last.flatten()
    }

    /// Looks while nothing more is played; the looks until nothing is shown any more.
    fn fall(&mut self) -> usize {
        for i in 0..1000 {
            if self.desk.look(LOOK).iter().any(|display| display.shown.is_none()) {
                assert!((0..100).all(|_| self.desk.look(LOOK).is_empty()), "nothing after the end");
                return i;
            }
        }
        panic!("it never ends");
    }
}

fn stereo(rate: u32, secs: f64, sample: impl FnMut(usize) -> f32) -> Vec<f32> {
    (0..(f64::from(rate) * secs) as usize).map(sample).flat_map(|sample| [sample; 2]).collect()
}

fn sine(rate: u32, freq: f64) -> Vec<f32> {
    let turn = std::f64::consts::TAU * freq / f64::from(rate);
    stereo(rate, 4.0, |i| (turn * i as f64).sin() as f32)
}

/// White noise, 3 dB per octave upwards in bands of a constant share.
fn noise(rate: u32, secs: f64) -> Vec<f32> {
    let mut state = 0x9e37_79b9_u32;
    stereo(rate, secs, move |_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32
    })
}

const FLAT: EffectSettings = EffectKind::Eq([None; jq_engine::MAX_BANDS]).mixed(0.0, 1.0);

fn spectrum(shown: Option<Shown>) -> Arc<Spectrum> {
    let Some(Shown::Spectrum(spectrum)) = shown else { panic!("{shown:?}") };
    spectrum
}

fn dynamics(shown: Option<Shown>) -> Arc<Dynamics> {
    let Some(Shown::Dynamics(dynamics)) = shown else { panic!("{shown:?}") };
    dynamics
}

fn tilt(freq: f64) -> f32 {
    (1.5 * (freq / 1000.0).log2()) as f32
}

/// The loudest band is the one next to a sine, and as loud as that, at any sample rate.
#[test]
fn a_sine_stands_where_it_is() {
    for rate in [32_000, 44_100, 48_000, 96_000, 192_000] {
        for freq in [60.0, 250.0, 440.0, 1000.0, 5000.0, 12_000.0] {
            let mut rig = Rig::new(rate, sine(rate, freq), FLAT, EffectType::Eq);
            let Spectrum { before, after } = *spectrum(rig.run(60));
            assert_eq!(before, after);
            let loudest = (0..POINTS).max_by(|a, b| before[*a].total_cmp(&before[*b])).unwrap();
            let away = (freq_of(loudest) / freq).log2().abs();
            assert!(away <= 1.0 / 12.0, "{freq} at {rate}: {}", freq_of(loudest));
            // (A band down there is narrower than what the window makes of a sine.)
            let least = if freq < 100.0 { -3.0 } else { -1.0 };
            let level = before[loudest] - tilt(freq);
            assert!((least..0.3).contains(&level), "{freq} at {rate}: {level}");
            // Two octaves away there is nothing of it.
            for (i, level) in before.iter().enumerate() {
                let octaves = (freq_of(i) / freq).log2().abs();
                assert!(octaves < 2.0 || *level < -50.0, "{freq} at {rate}: {level} at {}", freq_of(i));
            }
        }
    }
}

/// A sine between the bins at the low end, where they are further apart than the bands, is one smooth hump: down its
/// sides the steps from band to band change little by little.
#[test]
fn a_low_sine_has_no_ridges() {
    for freq in [30.0, 34.0, 37.0, 41.0, 44.0, 47.0, 52.0, 60.0] {
        let mut rig = Rig::new(48_000, sine(48_000, freq), FLAT, EffectType::Eq);
        let levels = spectrum(rig.run(60)).before;
        let top = levels.iter().copied().fold(f32::MIN, f32::max);
        for (i, near) in
            levels.windows(3).enumerate().filter(|(_, near)| near.iter().all(|level| *level > top - 30.0))
        {
            let bend = near[0] - 2.0 * near[1] + near[2];
            assert!(bend.abs() < 5.0, "{freq}: {bend} at {}", freq_of(i + 1));
        }
    }
}

/// What lies between before and after is the curve of the equalizer.
#[test]
fn the_gap_is_what_the_equalizer_does() {
    let bands = [
        (BandShape::LowShelf, 100.0, 9.0, 0.7),
        (BandShape::Bell, 700.0, -12.0, 1.0),
        (BandShape::HighShelf, 6000.0, 6.0, 0.7),
    ];
    let mut settings = [None; jq_engine::MAX_BANDS];
    let mut eq = Equalizer { bands: Vec::new(), ..Equalizer::default() };
    for (to, (shape, freq, gain_db, q)) in settings.iter_mut().zip(bands) {
        *to = Some(Band { shape, freq, gain_db, q });
        let shape = match shape {
            BandShape::LowShelf => jq_show::BandShape::LowShelf,
            BandShape::HighShelf => jq_show::BandShape::HighShelf,
            _ => jq_show::BandShape::Bell,
        };
        let [freq, gain_db, q] = [freq, gain_db, q].map(f64::from);
        eq.bands.push(EqBand { shape, freq, gain_db, q, ..EqBand::default() });
    }
    for rate in [44_100, 48_000, 96_000] {
        let mut rig = Rig::new(rate, noise(rate, 4.0), EffectKind::Eq(settings).into(), EffectType::Eq);
        rig.run(30);
        let mut gaps = [0.0; POINTS];
        for _ in 0..60 {
            let shown = spectrum(rig.run(1));
            for (i, gap) in gaps.iter_mut().enumerate() {
                *gap += f64::from(shown.after[i] - shown.before[i]) / 60.0;
            }
        }
        for (i, gap) in gaps.into_iter().enumerate() {
            let freq = freq_of(i);
            let drawn = eq.response_db(freq, rate.into());
            assert!((gap - drawn).abs() < 0.8, "{freq} at {rate}: {gap} and {drawn}");
        }
    }
}

/// Noise as loud in every octave as it is made: evenly, without a step where one length takes over from the other.
#[test]
fn noise_is_even() {
    let mut rig = Rig::new(48_000, noise(48_000, 10.0), FLAT, EffectType::Eq);
    rig.run(30);
    let mut levels = [0.0; POINTS];
    for _ in 0..200 {
        let shown = spectrum(rig.run(1));
        levels.iter_mut().zip(shown.before).for_each(|(sum, level)| *sum += level / 200.0);
    }
    // 4.5 dB per octave with the tilt.
    let flat: Vec<f32> = levels.iter().enumerate().map(|(i, level)| level - 4.5 * i as f32 / 12.0).collect();
    // (Few bins give a band that moves more, and rises faster than it falls.)
    for part in flat[36..].windows(12) {
        assert!((part[0] - part[11]).abs() < 2.0, "{flat:?}");
    }
    let (low, high) = (flat[48..60].iter().sum::<f32>() / 12.0, flat[100..112].iter().sum::<f32>() / 12.0);
    assert!((low - high).abs() < 2.5, "{low} {high}");
}

/// Silence shows nothing; a sound rises at once and falls in a second or two, whether silence follows, the cue is
/// paused or it is gone.
#[test]
fn a_spectrum_falls_to_nothing() {
    let mut rig = Rig::new(48_000, vec![0.0; 48_000 * 4], FLAT, EffectType::Eq);
    assert_eq!(rig.run(60), None);

    let mut samples = sine(48_000, 1000.0);
    samples[48_000 * 4..].fill(0.0);
    let mut rig = Rig::new(48_000, samples, FLAT, EffectType::Eq);
    let peak = |shown| spectrum(shown).after.into_iter().fold(SILENT_DB, f32::max);
    assert!(peak(rig.run(5)) > -6.0, "at once");
    rig.run(54);
    assert!(peak(rig.run(8)) > -20.0, "slowly");
    assert_eq!(rig.run(60), None);

    for gone in [false, true] {
        let mut rig = Rig::new(48_000, sine(48_000, 1000.0), FLAT, EffectType::Eq);
        rig.run(10);
        if gone {
            let EffectTarget::Voice(voice) = rig.target else { unreachable!() };
            rig.controller.stop(voice).unwrap();
            rig.play();
        }
        assert!((30..90).contains(&rig.fall()), "{gone}");
        assert_eq!(rig.desk.looks.is_empty(), gone, "nothing is kept of what is gone");
    }
}

/// A look between two callbacks finds nothing new, and shows the same.
#[test]
fn long_callbacks_do_not_make_it_flicker() {
    let mut rig = Rig::new(48_000, sine(48_000, 1000.0), FLAT, EffectType::Eq);
    rig.run(30);
    let shown = rig.run(1);
    for _ in 0..3 {
        assert_eq!(rig.desk.look(LOOK)[0].shown, shown);
    }
}

fn compressor() -> EffectSettings {
    EffectKind::Compressor {
        threshold_db: -20.0,
        ratio: 4.0,
        knee_db: 6.0,
        attack: 0.001,
        release: 0.05,
        gain_db: 6.0,
        detector: DetectorSettings::WHOLE,
    }
    .into()
}

#[test]
fn a_compressor_shows_its_levels_and_what_it_did() {
    for rate in [44_100, 48_000, 96_000] {
        // Loud for two seconds, then silent.
        let mut samples = sine(rate, 1000.0);
        samples.iter_mut().for_each(|sample| *sample *= 0.5);
        samples[rate as usize * 4..].fill(0.0);
        let mut rig = Rig::new(rate, samples, compressor(), EffectType::Compressor);
        let own = jq_show::Compressor { gain_db: 6.0, ..jq_show::Compressor::default() };
        let shown = dynamics(rig.run(45));
        let (input, output) = (level_db(shown.input[0]), level_db(shown.output[0]));
        assert!((input + 6.02).abs() < 0.1, "{input}");
        assert!((f64::from(output) - own.output_db(-6.02)).abs() < 0.5, "{output}");
        assert_eq!(shown.history.len(), HISTORY);
        let last = shown.history[HISTORY - 1];
        assert!((last.level_db + 6.02).abs() < 0.1, "{last:?}");
        assert!((f64::from(last.reduction_db) - own.reduction_db(-6.02)).abs() < 0.6, "{last:?}");
        // The history is a second and a half long so far, and scrolls out with the silence.
        let loud = |shown: &Dynamics| shown.history.iter().filter(|moment| moment.level_db > -20.0).count();
        assert!((43..=46).contains(&loud(&shown)), "{}", loud(&shown));
        let shown = dynamics(rig.run(60));
        assert!((58..=62).contains(&loud(&shown)), "{}", loud(&shown));
        assert_eq!(rig.run(HISTORY), None);
    }
    let mut rig = Rig::new(48_000, sine(48_000, 1000.0), compressor(), EffectType::Compressor);
    rig.run(20);
    let looks = rig.fall();
    assert!((HISTORY..HISTORY + 10).contains(&looks), "paused, it scrolls out: {looks}");
}

/// What its detector goes by is shown apart from what goes in.
#[test]
fn a_compressor_shows_what_its_detector_hears() {
    let mut settings = compressor();
    if let EffectKind::Compressor { detector, .. } = &mut settings.kind {
        detector.low_cut = 2000.0;
    }
    let mut rig = Rig::new(48_000, sine(48_000, 1000.0), settings, EffectType::Compressor);
    let shown = dynamics(rig.run(45));
    let [input, heard] = [shown.input, shown.heard].map(|peaks| level_db(peaks[0]));
    // 12 dB per octave, an octave below the corner.
    assert!(input.abs() < 0.1 && (heard + 12.3).abs() < 0.3, "{input} and {heard}");
    assert!((shown.history[HISTORY - 1].level_db - heard).abs() < 0.1);
}

/// Its noise is a level that comes out although nothing goes in.
#[test]
fn a_lofi_shows_its_levels() {
    let lofi =
        EffectKind::Lofi { drive: 0.5, bit_depth: 8.0, sample_rate: 8000.0, noise: 1.0, crackle: 0.0 }.into();
    let mut samples = sine(48_000, 1000.0);
    samples[48_000 * 4..].fill(0.0);
    let mut rig = Rig::new(48_000, samples, lofi, EffectType::Lofi);
    let shown = dynamics(rig.run(30));
    assert!((shown.input[0] - 1.0).abs() < 0.01 && shown.output[0] > 0.2, "{:?}", shown.output);
    let shown = dynamics(rig.run(60));
    assert!(shown.input == [0.0; 2] && shown.output[0] > 0.01, "{:?}", shown.output);
}

#[test]
fn an_echo_shows_how_loud_it_comes_out() {
    let delay = EffectKind::Delay { time: 0.5, feedback: 0.0, high_cut: 20_000.0, ping_pong: true }.into();
    let mut samples = vec![0.0; 48_000 * 8];
    samples[..200].fill(0.5);
    let mut rig = Rig::new(48_000, samples, delay, EffectType::Delay);
    let levels: Vec<[f32; 2]> = (0..30)
        .filter_map(|_| match rig.run(1) {
            Some(Shown::Level(level)) => Some(level),
            _ => None,
        })
        .collect();
    let loud: Vec<_> = levels.iter().filter(|level| **level != [0.0; 2]).collect();
    assert_eq!(loud, [&[0.5, 0.0]], "once, on the left");
    assert_eq!(rig.run(200), None);
}

fn field(shown: Option<Shown>) -> Arc<StereoField> {
    let Some(Shown::Stereo(field)) = shown else { panic!("{shown:?}") };
    field
}

/// Noise on the left and what `right` makes of it and of other noise, through a stereo that inverts nothing.
fn sides(right: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let (one, other) = (noise(48_000, 3.0), noise(48_000, 6.0));
    let other = &other[one.len()..];
    one.chunks(2).zip(other.chunks(2)).flat_map(|(one, other)| [one[0], right(one[0], other[0])]).collect()
}

fn unchanged() -> EffectSettings {
    EffectKind::Stereo { width: 1.0, choices: jq_engine::StereoChoices::default() }.into()
}

/// The correlation, and where the points are: up for what is the same on both sides, to the side for what is opposite,
/// and to the upper left for the left alone.
#[test]
fn a_stereo_shows_how_alike_its_sides_are() {
    type Right = fn(f32, f32) -> f32;
    let cases: [(Right, f32, [f32; 2]); 5] = [
        (|left, _| left, 1.0, [0.0, 1.0]),
        (|left, _| -left, -1.0, [1.0, 0.0]),
        (|_, other| other, 0.0, [1.0, 1.0]),
        (|_, _| 0.0, 0.0, [-1.0, 1.0]),
        (|left, other| left * 0.6 + other * 0.8, 0.6, [0.5, 1.0]),
    ];
    for (right, correlation, along) in cases {
        let mut rig = Rig::new(48_000, sides(right), unchanged(), EffectType::Stereo);
        let shown = field(rig.run(60));
        let found = shown.correlation.unwrap();
        assert!((found - correlation).abs() < 0.06, "{found}, not {correlation}");
        assert_eq!(shown.points.len(), TRACE);
        let reach = shown.points.iter().map(|[x, y]| x.abs() + y.abs()).fold(0.0, f32::max);
        assert!((0.9..=1.001).contains(&reach), "as large as fits: {reach}");
        let sums = shown
            .points
            .iter()
            .fold([0.0; 3], |[across, up, both], [x, y]| [across + x * x, up + y * y, both + x * y]);
        match along {
            [0.0, _] => assert_eq!(sums[0], 0.0),
            [_, 0.0] => assert_eq!(sums[1], 0.0),
            [-1.0, _] => assert!((sums[0] - sums[1]).abs() < 1e-3 * sums[1] && sums[2] < 0.0),
            [across, _] => {
                let wide = (sums[0] / sums[1]).sqrt();
                assert!((wide - across).abs() < 0.12, "{wide}, not {across}");
                assert!(sums[2].abs() < 0.12 * sums[1]);
            }
        }
    }
}

/// It fills the picture whatever its level, but for what is hardly heard; and shows nothing in silence.
#[test]
fn a_field_is_as_large_at_any_level_and_gone_in_silence() {
    for (level, least) in [(1.0, 0.9), (0.03, 0.9), (0.0002, 0.0)] {
        let samples = sides(|left, _| left).iter().map(|sample| sample * level).collect();
        let mut rig = Rig::new(48_000, samples, unchanged(), EffectType::Stereo);
        let shown = field(rig.run(60));
        let reach = shown.points.iter().map(|[x, y]| x.abs() + y.abs()).fold(0.0, f32::max);
        assert!(reach >= least && reach <= 1.001, "{level}: {reach}");
        assert_eq!(shown.correlation.is_some(), level > 0.001, "{level}");
    }
    // One that is quieter from one moment to the next grows into it.
    let mut samples = sides(|left, _| left);
    samples[96_000..].iter_mut().for_each(|sample| *sample *= 0.05);
    let mut rig = Rig::new(48_000, samples, unchanged(), EffectType::Stereo);
    let reach = |shown: Arc<StereoField>| shown.points.iter().map(|point| point[1]).fold(0.0, f32::max);
    rig.run(30);
    let (first, later) = (reach(field(rig.run(8))), reach(field(rig.run(40))));
    assert!(first < 0.3 && later > 0.8, "{first}, {later}");
    // Its points go within a moment, its bars take as long as those of the others.
    let mut last = None;
    let mut looks = 0;
    while let [EffectDisplay { shown: Some(Shown::Stereo(field)), .. }] = &rig.desk.look(LOOK)[..] {
        looks += 1;
        if looks == 12 {
            last = Some(field.clone());
        }
    }
    let last = last.unwrap();
    assert!(last.points.is_empty() && last.output == [0.0; 2]);
    assert!((100..150).contains(&looks), "{looks}");
}

/// Another tap of the same goes on with what is there, one at another sample rate begins anew, and what is no longer
/// watched is gone at once.
#[test]
fn a_desk_keeps_what_is_watched() {
    let mut rig = Rig::new(48_000, sine(48_000, 1000.0), FLAT, EffectType::Eq);
    rig.run(30);
    let reader = rig.controller.tap_effect(rig.target, EffectId(1)).unwrap().unwrap();
    rig.desk.take(EffectTap { of: rig.of.clone(), kind: EffectType::Eq, reader });
    let level = |shown| spectrum(shown).before[68];
    assert!(level(rig.run(1)) > -3.0);
    let mut other = Rig::new(96_000, sine(96_000, 100.0), FLAT, EffectType::Eq);
    let reader = other.controller.tap_effect(other.target, EffectId(1)).unwrap().unwrap();
    other.play();
    rig.desk.take(EffectTap { of: rig.of.clone(), kind: EffectType::Eq, reader });
    assert!(level(rig.run(1)) < -20.0);
    assert_eq!(rig.desk.looks.len(), 1);

    rig.desk.keep(&[a_key()]);
    assert_eq!((rig.desk.looks.len(), rig.desk.interval()), (0, None));
    rig.play();
    assert_eq!(rig.desk.look(LOOK), []);
}

/// The thread tells what it finds by itself, forgets what is not watched, and ends with whoever gives it orders.
#[test]
fn the_thread_works_while_something_is_watched() {
    let told = Arc::new(Mutex::new(Vec::new()));
    let feed: DisplayFeed = {
        let told = told.clone();
        Arc::new(move |displays| told.lock().unwrap().extend(displays))
    };
    let taken = |told: &Mutex<Vec<EffectDisplay>>| std::mem::take(&mut *told.lock().unwrap());
    let mut displays = Displays::new(feed.clone());
    displays.watch(Vec::new());
    assert!(displays.orders.is_none(), "no thread for nothing");

    let mut rig = Rig::new(48_000, sine(48_000, 1000.0), FLAT, EffectType::Eq);
    let reader = rig.controller.tap_effect(rig.target, EffectId(1)).unwrap().unwrap();
    let handle = reader.handle();
    displays.tap(EffectTap { of: rig.of.clone(), kind: EffectType::Eq, reader });
    let until = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while seen.len() < 3 && Instant::now() < until {
        rig.play();
        std::thread::sleep(LOOK);
        seen.extend(taken(&told));
    }
    assert!(seen.len() >= 3 && seen.iter().all(|display| display.of == rig.of && display.shown.is_some()));
    assert!(handle.is_open());

    displays.watch(vec![a_key()]);
    let until = Instant::now() + Duration::from_secs(10);
    while handle.is_read() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!handle.is_read(), "nobody reads it any more");
    std::thread::sleep(LOOK * 6);
    taken(&told);
    rig.play();
    std::thread::sleep(LOOK * 6);
    assert_eq!(taken(&told), []);
    drop(displays);
    let until = Instant::now() + Duration::from_secs(10);
    // Its feed is let go of when it ends: the test's own is left.
    while Arc::strong_count(&feed) > 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(Arc::strong_count(&feed), 1);
}

/// What the thread takes for each kind of display: `cargo test --release -p jq-backend displays_cost -- --ignored
/// --nocapture`.
#[test]
#[ignore = "a measurement"]
fn displays_cost() {
    let limiter = EffectKind::Limiter { ceiling_db: -6.0, release: 0.1 }.into();
    for rate in [48_000, 96_000, 192_000] {
        let kinds =
            [(EffectType::Eq, FLAT), (EffectType::Limiter, limiter), (EffectType::Stereo, unchanged())];
        for (kind, settings) in kinds {
            let mut rig = Rig::new(rate, noise(rate, 11.0), settings, kind);
            let mut taken = Duration::ZERO;
            for _ in 0..300 {
                rig.play();
                let start = Instant::now();
                rig.desk.look(LOOK);
                taken += start.elapsed();
            }
            let share = taken.as_secs_f64() / (LOOK * 300).as_secs_f64() * 100.0;
            println!("{kind:?} at {rate} Hz: {:?} a look, {share:.2} % of one core", taken / 300);
        }
    }
}
