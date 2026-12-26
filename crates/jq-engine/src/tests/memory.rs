//! Whether all memory of the engine is there before the audio thread uses it.

use super::*;

/// Page faults of this thread so far.
fn faults() -> i64 {
    // SAFETY: it only fills in the structure, for which zeros are valid.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_THREAD, &mut usage);
        usage
    };
    usage.ru_minflt + usage.ru_majflt
}

/// Page faults in the callbacks of an engine new from the start, in which voices with all that needs memory begin. Also
/// gives the engine, whose memory the next one is not to get.
fn faults_of_a_new_engine() -> (i64, (Controller, Mixer)) {
    let effect = |(i, kind): (usize, EffectKind)| EffectParams {
        id: EffectId(i as u64),
        on: true,
        settings: kind.mixed(1.0, 0.5),
    };
    let effects: Vec<_> = [
        EffectKind::Delay { time: 1.0, feedback: 0.5, high_cut: 5000.0, ping_pong: false },
        EffectKind::Reverb {
            decay: 2.0,
            pre_delay: 0.02,
            size: 1.0,
            damping: 0.5,
            low_cut: 100.0,
            high_cut: 9000.0,
        },
    ]
    .into_iter()
    .enumerate()
    .map(effect)
    .collect();
    let (mut ctl, mut mix) = engine(EngineConfig::new(48_000, 2));
    ctl.set_matrix(Matrix::new(Matrix::pair(0, 0)));
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(48_000, vec![0.1; 960_000]));
    let mut out = vec![0.1; 128];
    let mut inside = 0;
    for i in 0..3000 {
        if i % 10 == 0 && i < 400 {
            let effects = if i % 100 == 0 { effects.clone() } else { Vec::new() };
            ctl.play(VoiceParams { effects, ..VoiceParams::new(buffer.clone()) }).unwrap();
        }
        let before = faults();
        mix.process(&mut out);
        inside += faults() - before;
        ctl.poll_events().for_each(drop);
    }
    (inside, (ctl, mix))
}

#[test]
fn the_audio_thread_touches_no_memory_first() {
    // The first one meets the program's own pages too, and the system may take some away at any time: what the engine
    // itself touches first it does each time.
    let (faults, _engines): (Vec<_>, Vec<_>) = (0..5).map(|_| faults_of_a_new_engine()).unzip();
    assert_eq!(faults.iter().min(), Some(&0), "{faults:?}");
}
