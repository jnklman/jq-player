//! What it costs to stay the same.

use std::time::Duration;

use super::*;

/// Of a report four times a second: run with `--ignored --nocapture`, also with `--release`.
#[test]
#[ignore = "a measurement"]
fn cost_of_a_report() {
    for count in [1, 50, 200] {
        // (More voices than 64 there are not; the others wait.)
        let cue = |i: usize| {
            let number = i.to_string();
            if i < 60 { sound(&number, "len60000.wav") } else { wait(&number, 60.0) }
        };
        let cues = (0..count).map(cue).collect();
        let mut pair = Pair::new(cues);
        for i in 0..count {
            let id = pair.id(&i.to_string());
            pair.act(Action::StartCue(id));
            pair.run(5);
        }
        pair.run(200);
        let state = pair.beside.runner.state(pair.beside.now());
        let running = state.active.len();
        assert_eq!(running + state.fading.len(), count);
        let mut times = [const { Vec::new() }; 4];
        let (mut size, mut judged) = (0, 0);
        for _ in 0..50 {
            pair.run(20);
            let (now, there) = (pair.lead.now(), pair.beside.now());
            let start = Instant::now();
            let runs = pair.lead.runner.snapshot(now);
            times[0].push(start.elapsed());
            let start = Instant::now();
            let packed = rmp_serde::to_vec_named(&runs).unwrap();
            times[1].push(start.elapsed());
            size = packed.len();
            let start = Instant::now();
            let runs: RunnerSnapshot = rmp_serde::from_slice(&packed).unwrap();
            times[2].push(start.elapsed());
            let start = Instant::now();
            let compared = pair.beside.runner.compare(&runs, there - now, there);
            times[3].push(start.elapsed());
            judged += usize::from(compared.judged && compared.offsets.len() == running);
        }
        println!(
            "{count} cues, {running} of them play: {size} bytes; {judged} of 50 compared (typical, worst)"
        );
        for (what, times) in ["made", "packed", "read", "compared"].iter().zip(&mut times) {
            times.sort();
            let [typical, worst]: [Duration; 2] = [times[25], times[49]];
            println!("  {what}: {typical:?}, {worst:?}");
        }
    }
}
