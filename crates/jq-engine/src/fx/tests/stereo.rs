//! The two sides: what each choice does, the width, and the way there.

use super::*;

const NONE: StereoChoices = StereoChoices { source: StereoSource::Both, swap: false, invert: [false; 2] };

fn stereo(width: f32, choices: StereoChoices) -> EffectSettings {
    EffectKind::Stereo { width, choices }.into()
}

fn heard(width: f32, choices: StereoChoices, input: Frame) -> Frame {
    through(&mut chain(HZ, &[stereo(width, choices)]), vec![input; 300])[299]
}

#[test]
fn unchanged_it_is_the_signal_to_the_bit() {
    let mut input = noise(5000);
    input[7] = [-0.0, 0.0];
    let bits = |frames: &[Frame]| frames.iter().map(|frame| frame.map(f32::to_bits)).collect::<Vec<_>>();
    let output = through(&mut chain(HZ, &[stereo(1.0, NONE)]), input.clone());
    assert_eq!(bits(&output), bits(&input));
    // Choices alone are exact as well.
    let choices = StereoChoices { swap: true, invert: [true, false], ..NONE };
    let output = through(&mut chain(HZ, &[stereo(1.0, choices)]), input.clone());
    assert!(output.iter().zip(&input).all(|(out, input)| *out == [-input[1], input[0]]));
}

#[test]
fn source_swap_polarity_and_width_come_in_that_order() {
    use StereoSource::{Both, Left, Right};
    let input = [0.5, 0.25];
    for (source, sides) in [(Both, input), (Left, [0.5; 2]), (Right, [0.25; 2])] {
        for swap in [false, true] {
            for invert in [[false, false], [true, false], [false, true], [true, true]] {
                for width in [0.0, 0.5, 1.0, 2.0] {
                    let [mut l, mut r] = sides;
                    if swap {
                        (l, r) = (r, l);
                    }
                    (l, r) = (if invert[0] { -l } else { l }, if invert[1] { -r } else { r });
                    let (middle, side) = ((l + r) / 2.0, (l - r) / 2.0 * width);
                    let choices = StereoChoices { source, swap, invert };
                    assert_eq!(
                        heard(width, choices, input),
                        [middle + side, middle - side],
                        "{choices:?} {width}"
                    );
                }
            }
        }
    }
}

/// Mono never raises the level, and the sum of both sides is the same at every width.
#[test]
fn the_middle_stays_as_loud_at_each_width() {
    for width in [0.0, 0.3, 1.0, 1.7, 2.0] {
        assert_eq!(heard(width, NONE, [0.5; 2]), [0.5; 2], "the same on both sides stays as it is");
        let [l, r] = heard(width, NONE, [0.5, 0.0]);
        assert!((l + r - 0.5).abs() < 1e-6 && l.abs() <= 0.75 && r.abs() <= 0.25);
    }
    let input = noise(HZ as usize);
    let level =
        |width| db(rms(&through(&mut chain(HZ, &[stereo(width, NONE)]), input.clone())) / rms(&input));
    assert!((level(0.0) + 3.0).abs() < 0.1, "unrelated sides lose 3 dB in mono: {}", level(0.0));
    assert!((level(2.0) - 4.0).abs() < 0.1, "and gain 4 at 200 %: {}", level(2.0));
    let loudest_mono = loudest(&through(&mut chain(HZ, &[stereo(0.0, NONE)]), input.clone()));
    assert!(loudest_mono <= loudest(&input));
}

/// The way of the width goes over the time of a move, that of a choice over the short blend, and from where they are.
#[test]
fn width_glides_and_choices_blend() {
    let inverted = StereoChoices { invert: [true, false], ..NONE };
    let mut chain = chain(HZ, &[stereo(1.0, NONE)]);
    let set = |chain: &mut Chain, settings, parts, frames| {
        let (params, curve) = (effect(0, settings), Curve::LINEAR);
        chain.change(EffectId(0), EffectChange::Set { params, parts, frames, curve, fade: true });
    };
    let input = |frames| vec![[0.5, 0.0]; frames];
    through(&mut chain, input(100));
    set(&mut chain, stereo(0.0, NONE), EffectParts::NONE.with(EffectPart::Width), 9600);
    let way = through(&mut chain, input(9600));
    assert!((way[4799][1] - 0.125).abs() < 1e-3 && way[9599] == [0.25; 2]);
    assert!(way.windows(2).all(|pair| pair[1][1] >= pair[0][1] && pair[1][1] - pair[0][1] < 1e-4));
    set(&mut chain, stereo(0.0, inverted), EffectParts::NONE, 960);
    let way = through(&mut chain, input(961));
    assert!((way[479][0]).abs() < 1e-3 && way[960] == [-0.25; 2]);
}

/// A signal and its inverse cancel halfway, so an inverted side is not to be blended in over the time of a cue: it is
/// there after 20 ms, and gone as soon when it is blended out.
#[test]
fn a_slow_way_in_or_out_never_stands_where_the_sides_cancel() {
    let inverted = stereo(1.0, StereoChoices { invert: [true, false], ..NONE });
    for from in [false, true] {
        let on = |on| EffectParams { on, ..effect(0, inverted) };
        let mut chain = Chain::new([on(from)], HZ);
        through(&mut chain, vec![[0.5; 2]; 100]);
        let (parts, curve) = (EffectParts::NONE.with(EffectPart::On), Curve::LINEAR);
        let change = EffectChange::Set { params: on(!from), parts, frames: 480_000, curve, fade: true };
        chain.change(EffectId(0), change);
        let way = through(&mut chain, vec![[0.5; 2]; 490_000]);
        let quiet = way.iter().filter(|frame| frame[0].abs() < 0.05).count();
        assert!((90..=100).contains(&quiet), "2 ms below -20 dB: {quiet} frames");
        assert!(way[960..].iter().all(|frame| *frame == [if from { 0.5 } else { -0.5 }, 0.5]));
        assert!(way.windows(2).all(|pair| (pair[1][0] - pair[0][0]).abs() < 0.0011));
    }
}

/// The width takes the whole time, there and back.
#[test]
fn the_width_is_blended_in_with_the_effect() {
    let on = |on| EffectParams { on, ..effect(0, stereo(0.0, NONE)) };
    let mut chain = Chain::new([on(false)], HZ);
    through(&mut chain, vec![[0.5, 0.0]; 100]);
    let (parts, curve) = (EffectParts::NONE.with(EffectPart::On), Curve::LINEAR);
    let change = EffectChange::Set { params: on(true), parts, frames: 9600, curve, fade: true };
    chain.change(EffectId(0), change);
    let way = through(&mut chain, vec![[0.5, 0.0]; 9700]);
    assert!((way[2399][1] - 0.0625).abs() < 1e-4 && (way[4799][1] - 0.125).abs() < 1e-4);
    assert_eq!(way[9699], [0.25; 2]);
}

#[test]
fn it_holds_nothing_of_what_it_heard() {
    let mut chain = chain(HZ, &[stereo(2.0, StereoChoices { swap: true, ..NONE })]);
    let mut input = noise(1000);
    input.extend(vec![[0.0; 2]; 256]);
    let output = through(&mut chain, input);
    assert!(output[1000..].iter().all(|frame| *frame == [0.0; 2]) && !chain.rings());
}
