//! The gate by itself: when it opens and closes, and how.

use super::*;
use crate::ramp::db_to_gain;

/// Threshold and range in dB, then attack, hold and release in frames.
fn gate([threshold_db, range_db]: [f32; 2], frames: [f32; 3]) -> EffectSettings {
    let [attack, hold, release] = frames.map(|frames| frames / HZ as f32);
    let detector = DetectorSettings::WHOLE;
    EffectKind::Gate { mode: GateMode::Gate, threshold_db, range_db, attack, hold, release, detector }.into()
}

/// [`gate`] as an expander of 1 to `ratio`.
fn expander(ratio: u32, levels: [f32; 2], frames: [f32; 3]) -> EffectSettings {
    let mut settings = gate(levels, frames);
    if let EffectKind::Gate { mode, .. } = &mut settings.kind {
        *mode = GateMode::Expander(ratio);
    }
    settings
}

/// Runs of a constant level (dB) for so many frames.
fn levels(runs: &[(f32, usize)]) -> Vec<Frame> {
    runs.iter().flat_map(|&(level, frames)| std::iter::repeat_n([db_to_gain(level); 2], frames)).collect()
}

/// The gain at each frame.
fn gains(chain: &mut Chain, input: &[Frame]) -> Vec<f32> {
    let heard = through(chain, input.to_vec());
    heard.iter().zip(input).map(|(heard, input)| heard[0] / input[0]).collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 2e-3
}

/// To the frame: it opens over the attack, stands through the hold, and is closed after the release.
#[test]
fn it_opens_holds_and_closes_in_its_times() {
    for range_db in [-80.0, -20.0] {
        let input = levels(&[(-60.0, 1000), (-20.0, 1000), (-60.0, 5000), (-20.0, 1000)]);
        let settings = gate([-40.0, range_db], [100.0, 480.0, 960.0]);
        let gain = gains(&mut chain(HZ, &[settings]), &input);
        let floor = if range_db == -80.0 { 0.0 } else { 0.1 };
        assert!(gain[..1000].iter().all(|&gain| near(gain, floor)));
        assert!(gain[1000] > floor && near(gain[1049], floor + (1.0 - floor) * 0.5), "{}", gain[1049]);
        assert!(gain[1098] < 1.0 && gain[1099..2480].iter().all(|&gain| gain == 1.0), "open to the bit");
        assert!(gain[2480] < 1.0, "at once behind the hold");
        // Even in dB, 60 of them over the release.
        let share = |i: usize| (gain[i] - floor) / (1.0 - floor);
        assert!((20.0 * share(2480 + 479).log10() + 30.0).abs() < 0.5, "{}", share(2959));
        assert!(share(2480 + 950) > 0.0 && near(gain[2480 + 960], floor));
        assert!(gain[2480 + 962..7000].iter().all(|&gain| near(gain, floor)));
        if floor == 0.0 {
            assert!(gain[2480 + 962..7000].iter().all(|&gain| gain == 0.0), "silence");
        }
        assert!(gain[7000] > floor && gain[7099] == 1.0, "and again");
    }
}

/// What comes in the hold keeps it open, and in the release it opens from where it is.
#[test]
fn it_goes_on_from_where_it_is() {
    let settings = gate([-40.0, -80.0], [400.0, 480.0, 2000.0]);
    let quiet = levels(&[(-20.0, 1000), (-60.0, 470), (-20.0, 1), (-60.0, 470), (-20.0, 100)]);
    assert!(gains(&mut chain(HZ, &[settings]), &quiet)[400..].iter().all(|&gain| gain == 1.0));
    for closes in [30, 130, 700] {
        let input = levels(&[(-20.0, 1000), (-60.0, 480 + closes), (-20.0, 1000), (-60.0, 3000)]);
        let gain = gains(&mut chain(HZ, &[settings]), &input);
        let turn = 1480 + closes;
        assert!(gain[turn - 1] < 0.95 && gain[turn] >= gain[turn - 1], "{closes}");
        let steps = gain[400..].windows(2).map(|pair| (pair[1] - pair[0]).abs());
        assert!(steps.fold(0.0, f32::max) < 0.005, "no step anywhere");
        assert!(gain[turn..turn + 1000].windows(2).all(|pair| pair[1] >= pair[0]) && gain[turn + 400] == 1.0);
        // Out of the attack, too.
        let input = levels(&[(-60.0, 100), (-20.0, 1), (-60.0, 3000)]);
        let short = gate([-40.0, -80.0], [4000.0, 480.0, 2000.0]);
        let gain = gains(&mut chain(HZ, &[short]), &input);
        let top = gain.iter().copied().fold(0.0, f32::max);
        assert!((0.02..0.2).contains(&top) && gain[3000] == 0.0, "{top}");
        assert!(gain.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 1e-3));
    }
}

/// How often it begins to close.
fn closings(chain: &mut Chain, input: &[Frame]) -> usize {
    // (The gain beside the signal, which has zeros.)
    let mut closed = 0;
    let mut before = 0.0;
    for block in input.chunks(16) {
        let mut block = block.to_vec();
        chain.run(&mut block, KeyAt::NONE);
        let down = chain.take_reductions().map(|(_, db)| db).fold(0.0, f32::max);
        closed += usize::from(down > 0.0 && before == 0.0);
        before = down;
    }
    closed
}

/// A level that goes to and fro about the threshold opens it once, also one of bass with the shortest hold; without the
/// distance between opening and closing it would chatter.
#[test]
fn a_level_near_the_threshold_does_not_chatter() {
    for freq in [50.0, 300.0, 3000.0] {
        let sway = |most: f64| -> Vec<Frame> {
            let sample = |i: usize| {
                let at = i as f64 / f64::from(HZ);
                let level = -30.0 + most * (TAU * 7.0 * at).sin();
                [(10f64.powf(level / 20.0) * (TAU * freq * at).sin()) as f32; 2]
            };
            (0..2 * HZ as usize).map(sample).collect()
        };
        let settings = gate([-30.0, -80.0], [24.0, 0.0, 480.0]);
        assert_eq!(closings(&mut chain(HZ, &[settings]), &sway(1.5)), 1, "{freq}: only at the beginning");
        assert!(closings(&mut chain(HZ, &[settings]), &sway(12.0)) > 10, "{freq}: a real rest closes it");
    }
}

/// Between the two thresholds it stays as it is, open or closed.
#[test]
fn it_stays_as_it_is_between_its_thresholds() {
    let settings = gate([-40.0, -80.0], [24.0, 480.0, 480.0]);
    let between = -40.0 - GATE_HYSTERESIS_DB + 0.1;
    let input = levels(&[(between, 3000), (-39.9, 100), (between, 9000), (between - 0.2, 3000)]);
    let gain = gains(&mut chain(HZ, &[settings]), &input);
    assert!(gain[..3000].iter().all(|&gain| gain == 0.0));
    assert!(gain[3024..12_100 + 480].iter().all(|&gain| gain == 1.0));
    assert!(gain[14_000] == 0.0);
}

/// The shortest attack there is, however short it is asked for, is a curve of half a millisecond and no step.
#[test]
fn the_shortest_times_do_not_click() {
    let settings = gate([-40.0, -80.0], [0.0; 3]);
    let gain =
        gains(&mut chain(HZ, &[settings]), &levels(&[(-60.0, 100), (0.0, 500), (-60.0, 1500), (0.0, 500)]));
    let up = gain.windows(2).map(|pair| pair[1] - pair[0]).fold(0.0, f32::max);
    let down = gain.windows(2).map(|pair| pair[0] - pair[1]).fold(0.0, f32::max);
    assert!(up < 1.55 / 24.0 && down < 0.03, "{up}, {down}");
    assert!(gain[100] < 0.01 && gain[123] == 1.0);
}

/// What it reports: the whole range, silence as the lowest there is, and nothing while it is open.
#[test]
fn it_tells_what_it_takes_away() {
    for (range_db, told) in [(-80.0, 80.0), (-100.0, 80.0), (-79.0, 79.0), (-20.0, 20.0), (0.0, 0.0)] {
        let mut chain = chain(HZ, &[gate([-40.0, range_db], [24.0, 480.0, 480.0])]);
        through(&mut chain, levels(&[(-60.0, 256)]));
        let down: Vec<_> = chain.take_reductions().map(|(_, db)| db).collect();
        assert!((down.first().copied().unwrap_or(0.0) - told).abs() < 0.01, "{range_db}: {down:?}");
        through(&mut chain, levels(&[(-20.0, 256)]));
        chain.take_reductions().for_each(drop);
        through(&mut chain, levels(&[(-20.0, 256)]));
        assert!(chain.take_reductions().all(|(_, db)| db == 0.0));
    }
}

/// The range glides also from and to silence.
#[test]
fn the_range_glides_to_silence_and_back() {
    let (settings, silent) =
        (gate([-10.0, -20.0], [24.0, 480.0, 480.0]), gate([-10.0, -80.0], [24.0, 480.0, 480.0]));
    let mut chain = chain(HZ, &[settings]);
    let quiet = levels(&[(-30.0, 9600)]);
    let mut gain = Vec::new();
    for to in [silent, settings] {
        let params = effect(0, to);
        let parts = EffectParts::NONE.with(EffectPart::Range);
        let change = EffectChange::Set { params, parts, frames: 4800, curve: Curve::LINEAR, fade: true };
        chain.change(params.id, change);
        gain.extend(gains(&mut chain, &quiet));
        assert_eq!(gain[gain.len() - 1], if to == silent { 0.0 } else { db_to_gain(-20.0) });
    }
    // 60 dB in a tenth of a second.
    assert!((20.0 * gain[2400].log10() + 50.0).abs() < 0.5, "{}", gain[2400]);
    assert!(gain.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 5e-4));
}

/// The cuts keep a rumble from opening it, and are not heard.
#[test]
fn a_rumble_does_not_open_it() {
    let mut settings = gate([-40.0, -80.0], [24.0, 480.0, 480.0]);
    let sine = |freq: f64| -> Vec<Frame> {
        (0..HZ).map(|i| [(0.3 * (TAU * freq * f64::from(i) / f64::from(HZ)).sin()) as f32; 2]).collect()
    };
    let last = HZ as usize / 2..;
    let heard = |settings, freq| through(&mut chain(HZ, &[settings]), sine(freq))[last.clone()].to_vec();
    assert_eq!(heard(settings, 40.0), sine(40.0)[last.clone()]);
    settings.set(EffectPart::LowCut, 600.0);
    assert_eq!(loudest(&heard(settings, 40.0)), 0.0);
    assert_eq!(heard(settings, 2000.0), sine(2000.0)[last.clone()]);
}

/// The further below the threshold, the lower, down to the range; above it nothing is changed, to the bit.
#[test]
fn an_expander_lowers_the_more_the_quieter_it_is() {
    for ratio in [2, 3, 4] {
        for (below, range_db) in [(-3.0, -80.0), (-10.0, -80.0), (-10.0, -15.0), (-25.0, -30.0), (0.5, -80.0)]
        {
            let settings = expander(ratio, [-30.0, range_db], [100.0, 480.0, 960.0]);
            // From above and from below.
            for before in [-10.0, -70.0] {
                let input = levels(&[(before, 3000), (-30.0 + below, 6000)]);
                let gain = gains(&mut chain(HZ, &[settings]), &input)[8999];
                let wanted = ((ratio - 1) as f32 * below).max(range_db).min(0.0);
                assert!((20.0 * gain.log10() - wanted).abs() < 0.01, "1:{ratio} at {below}: {gain}");
                assert!(below < 0.0 || gain == 1.0);
            }
        }
    }
}

/// A steady tone below the threshold, also of bass with the shortest hold, is lowered evenly and so keeps its shape.
#[test]
fn an_expander_does_not_distort() {
    for (freq, hold) in [(60.0, 0.0), (300.0, 0.0), (45.0, 960.0)] {
        let sine: Vec<Frame> =
            (0..HZ).map(|i| [(0.01 * (TAU * freq * f64::from(i) / f64::from(HZ)).sin()) as f32; 2]).collect();
        let settings = expander(3, [-30.0, -80.0], [96.0, hold, 4800.0]);
        let heard = through(&mut chain(HZ, &[settings]), sine.clone());
        // 10 dB below, so 20 dB lower.
        for (heard, input) in heard[24_000..].iter().zip(&sine[24_000..]) {
            assert!(
                (heard[0] - input[0] * 0.1).abs() < 0.01 * 0.1 * 0.01,
                "{freq}: {} {}",
                heard[0],
                input[0]
            );
        }
    }
}

/// It opens over its attack, holds what it has heard, and lowers over its release.
#[test]
fn an_expander_keeps_its_times() {
    let settings = expander(2, [-20.0, -80.0], [100.0, 480.0, 960.0]);
    let input = levels(&[(-60.0, 2000), (-10.0, 1000), (-60.0, 4000)]);
    let gain = gains(&mut chain(HZ, &[settings]), &input);
    assert!(
        near(gain[1999], 0.01) && near(gain[2048], 0.5) && gain[2100..3480].iter().all(|&gain| gain == 1.0)
    );
    // At most a seventh of the hold longer.
    assert!(gain[3480 + 70] < 1.0 && near(gain[3480 + 70 + 960], 0.01));
    let steps = gain.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    assert!(steps.fold(0.0, f32::max) < 0.0101);
}

/// Made another kind of gate while it sounds, it goes on from the gain it has.
#[test]
fn another_mode_makes_no_step() {
    let plain = gate([-30.0, -40.0], [200.0, 480.0, 960.0]);
    let modes = [plain, expander(2, [-30.0, -40.0], [200.0, 480.0, 960.0])];
    for level in [-50.0, -32.0, -10.0] {
        for (from, to) in [(0, 1), (1, 0)] {
            let mut chain = chain(HZ, &[modes[from]]);
            let sound = levels(&[(level, 4800)]);
            let mut gain = gains(&mut chain, &sound);
            let params = effect(0, modes[to]);
            let parts = EffectParts::NONE;
            let change = EffectChange::Set { params, parts, frames: 480, curve: Curve::LINEAR, fade: false };
            chain.change(params.id, change);
            gain.extend(gains(&mut chain, &sound));
            let turn = &gain[4700..];
            assert!(turn.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.01), "{level}: {from}");
            let settled = [20.0 * gain[4799].log10(), 20.0 * gain[9599].log10()];
            let lowered = |mode: usize| match (level, mode) {
                (-10.0, _) => 0.0,
                (-50.0, 1) => -20.0,
                (-32.0, 1) => -2.0,
                // Between its two thresholds a gate stays as it is, and this one has been closed all along.
                _ => -40.0,
            };
            assert!((settled[0] - lowered(from)).abs() < 0.05, "{level}: {settled:?}");
            // (Taken over from an expander there, it is open enough to stay so.)
            let to = if (level, to) == (-32.0, 0) { 0.0 } else { lowered(to) };
            assert!((settled[1] - to).abs() < 0.05, "{level}: {settled:?}");
        }
    }
}
