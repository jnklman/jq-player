//! A show with effects that runs for hours while anything is done to it in any order: nothing may panic, get out of
//! bounds or stay behind.

use super::*;

pub(super) struct Dice(fastrand::Rng);

impl Dice {
    pub(super) fn new(seed: u64) -> Self {
        Self(fastrand::Rng::with_seed(seed))
    }

    fn roll(&mut self, sides: usize) -> usize {
        self.0.usize(..sides)
    }

    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())].clone()
    }

    fn secs(&mut self, most: f64) -> f64 {
        if self.roll(4) == 0 { 0.0 } else { self.0.f64() * most }
    }

    /// Somewhere in its range, often at its ends.
    fn value(&mut self, value: EffectValue) -> f64 {
        let (min, max) = value.range().into_inner();
        match self.roll(5) {
            0 => min,
            1 => max,
            _ => min + (max - min) * self.0.f64() * 0.9,
        }
    }

    fn effect(&mut self) -> Effect {
        let on_bus = self.roll(2) == 0;
        let mut effect = Effect::new(EffectKind::new(self.pick(&EffectType::ALL), on_bus));
        for (value, _) in effect.kind.values() {
            if self.roll(2) == 0 {
                let to = self.value(value);
                effect.kind.set_value(value, to);
            }
        }
        self.shape(&mut effect);
        effect.off = self.roll(5) == 0;
        effect
    }

    /// Other shapes, slopes and switches for some bands of an equalizer, and more or fewer of them; other sides for echoes
    /// and a stereo, another bus to go by.
    fn shape(&mut self, effect: &mut Effect) {
        let eq = match &mut effect.kind {
            EffectKind::Eq(eq) => eq,
            EffectKind::Delay(delay) => {
                delay.ping_pong ^= self.roll(4) == 0;
                return;
            }
            EffectKind::Stereo(stereo) => {
                if self.roll(2) == 0 {
                    stereo.source = self.pick(&StereoSource::ALL);
                    (stereo.swap, stereo.invert_left) = (self.roll(3) == 0, self.roll(3) == 0);
                    stereo.invert_right = self.roll(3) == 0;
                }
                return;
            }
            // From what was thrown before, so that all else comes as it would without.
            kind @ (EffectKind::Compressor(_) | EffectKind::Gate(_)) => {
                let threshold = kind.value(EffectValue::Threshold).unwrap_or_default();
                let sides = [None, Some("main"), Some("a"), Some("b"), Some("c"), Some("gone"), Some("")];
                if let Some(bus) = sides.get((threshold.abs() * 100.0) as usize % 20) {
                    kind.set_side_chain(bus.map(String::from));
                }
                return;
            }
            _ => return,
        };
        match self.roll(6) {
            0 => eq.bands.truncate(self.roll(5)),
            1 => eq
                .bands
                .resize(self.roll(9).max(eq.bands.len()), EqBand { gain_db: 6.0, ..EqBand::default() }),
            _ => {}
        }
        for band in &mut eq.bands {
            if self.roll(3) == 0 {
                (band.shape, band.slope) = (self.pick(&BandShape::ALL), self.pick(&Slope::ALL));
                band.off = self.roll(4) == 0;
            }
        }
    }

    fn chain(&mut self) -> Vec<Effect> {
        (0..self.roll(5)).map(|_| self.effect()).collect()
    }

    /// Another chain that has something of `chain`.
    fn changed(&mut self, chain: &[Effect]) -> Vec<Effect> {
        let mut chain = chain.to_vec();
        match self.roll(6) {
            0 => chain.reverse(),
            1 if !chain.is_empty() => drop(chain.remove(self.roll(chain.len()))),
            2 if chain.len() < MAX_EFFECTS => chain.insert(self.roll(chain.len() + 1), self.effect()),
            3 => return self.chain(),
            _ => {
                for effect in &mut chain {
                    effect.off ^= self.roll(4) == 0;
                    self.shape(effect);
                    for (value, _) in effect.kind.values() {
                        if self.roll(3) == 0 {
                            let to = self.value(value);
                            effect.kind.set_value(value, to);
                        }
                    }
                }
            }
        }
        chain
    }

    /// An effect cue, some of whose effects are left alone.
    fn state(&mut self, targets: Targets, duration: f64) -> CueKind {
        let mut cue = EffectCue { chain: self.chain().into(), duration, ..EffectCue::new(targets) };
        self.leave_alone(&mut cue);
        CueKind::Effect(cue)
    }

    fn leave_alone(&mut self, cue: &mut EffectCue) {
        for id in cue.chain.iter().map(|effect| effect.id).collect::<Vec<_>>() {
            cue.set_included(id, self.roll(4) != 0);
        }
    }

    /// Other triggers for a sound cue or each item of a playlist, that start any of `cues` or have a copy of one of their own.
    fn set_triggers(&mut self, cue: &mut Cue, cues: &[Cue]) {
        let trigger = |dice: &mut Self| {
            let at = dice.secs(1.2);
            let started = &cues[dice.roll(cues.len())];
            if dice.roll(3) == 0 {
                let mut own = started.copy();
                // (Its number goes.)
                own.visit_mut(&mut |cue| cue.title.clone_from(&cue.number));
                return triggers::own::has(at, own);
            }
            triggers::starts(at, started)
        };
        for marks in super::cue_storm::marks_of(cue) {
            *marks = (0..self.roll(4)).map(|_| trigger(self)).collect();
        }
        cue.settle_own_cues();
    }

    fn targets(&mut self, cues: &[CueId]) -> Targets {
        match self.roll(4) {
            0 => Targets::All(AllKeyword::All),
            1 => Targets::Bus { bus: self.pick(&BUSSES).into() },
            2 => Targets::Previous(PreviousKeyword::Previous),
            _ => Targets::Cues(vec![self.pick(cues)]),
        }
    }
}

pub(super) const BUSSES: [&str; 4] = ["main", "a", "b", "c"];

/// Sounds, playlists and a group, each with a follow, on busses with effects, and the cues that act on them.
pub(super) fn show(dice: &mut Dice) -> Show {
    let follow = |dice: &mut Dice, cue: Cue| match dice.roll(5) {
        0 => with_follow(cue, FollowWhen::End),
        1 => with_follow(cue, FollowWhen::After { secs: dice.secs(1.0) }),
        2 => with_follow(cue, FollowWhen::BeforeEnd { secs: 0.1 }),
        3 => with_follow(cue, FollowWhen::AfterEnd { secs: 0.2 }),
        _ => cue,
    };
    let sounding = |dice: &mut Dice, number: String| {
        let files = ["len50.wav", "len300.wav", "len900.wav", "len2500.wav"];
        let mut cue = match dice.roll(4) {
            0 => {
                playlist(&number, &[dice.pick(&files), dice.pick(&files)], dice.secs(0.2), dice.roll(3) == 0)
            }
            _ => sound(&number, dice.pick(&files)),
        };
        let effects = dice.chain();
        let fade = dice.secs(0.3);
        let speed = dice.pick(&[1.0, 1.0, 0.8, 1.5]);
        let sends = vec![
            BusSend { bus: dice.pick(&BUSSES[..2]).into(), level_db: -6.0 },
            BusSend { bus: dice.pick(&BUSSES[2..]).into(), level_db: -12.0 },
        ];
        match &mut cue.kind {
            CueKind::Sound(sound) => {
                (sound.effects, sound.busses, sound.fade_out) = (effects.into(), sends, fade);
                (sound.speed.rate, sound.end_fade) = (speed, dice.roll(2) == 0);
            }
            CueKind::Playlist(list) => {
                (list.effects, list.busses, list.fade_out) = (effects.into(), sends, fade)
            }
            _ => unreachable!(),
        }
        cue.second_trigger = dice.pick(&[SecondTrigger::Restart, SecondTrigger::Stop, SecondTrigger::Pause]);
        follow(dice, cue)
    };
    let mut cues: Vec<Cue> = (1..=8).map(|i| sounding(dice, i.to_string())).collect();
    let inside = (1..=3).map(|i| sounding(dice, format!("9.{i}"))).collect();
    cues.push(follow(dice, group_of("9", GroupMode::All, inside)));
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    for i in 10..24 {
        let targets = dice.targets(&ids);
        let secs = dice.secs(2.0);
        let kind = match i % 7 {
            0 => CueKind::Reset(ResetCue { targets, duration: secs }),
            1 => {
                let bus_effects = dice.pick(&BUSSES).into();
                dice.state(Targets::BusEffects { bus_effects }, secs)
            }
            2 | 3 => dice.state(targets, secs),
            4 => CueKind::Pause(PauseCue { targets, action: PauseAction::Toggle }),
            5 => {
                fade("", targets, dice.pick(&[VolumeAction::FadeTo, VolumeAction::FadeOut]), Some(secs)).kind
            }
            _ => stop_cue("", targets).kind,
        };
        let cue = follow(dice, control(&i.to_string(), kind));
        cues.insert(dice.roll(cues.len() + 1), cue);
    }
    let listed = cues.clone();
    for cue in &mut cues {
        if dice.roll(3) == 0 {
            dice.set_triggers(cue, &listed);
        }
    }
    let mut show = Show { cues, ..Show::default() };
    show.busses = BUSSES.map(|id| Bus { effects: dice.chain().into(), ..Bus::new(id, id) }).to_vec();
    show
}

/// Anything the operator can do.
fn meddle(rig: &mut Rig, dice: &mut Dice, shows: &mut Vec<Show>) {
    let show = rig.runner.show().clone();
    let cues: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    let cue = dice.pick(&cues);
    let bus: String = dice.pick(&BUSSES).into();
    let ms = dice.roll(1500) as u64;
    let fade = dice.secs(1.0);
    let to = match dice.roll(3) {
        0 => EffectTo::On(dice.pick(&[None, Some(true), Some(false)])),
        _ => {
            let value = dice.pick(&[
                EffectValue::Dry,
                EffectValue::Wet,
                EffectValue::Time,
                EffectValue::Decay,
                EffectValue::Size,
                EffectValue::Damping,
                EffectValue::LowCut,
                EffectValue::HighCut,
                EffectValue::Gain,
                EffectValue::Knee,
                EffectValue::Threshold,
                EffectValue::Range,
                EffectValue::Hold,
                EffectValue::Drive,
                EffectValue::BitDepth,
                EffectValue::SampleRate,
                EffectValue::Noise,
                EffectValue::Crackle,
                EffectValue::Width,
                EffectValue::BandFreq { band: 1 },
            ]);
            EffectTo::Value { value, to: dice.value(value), relative: dice.roll(3) == 0 }
        }
    };
    let effect = EffectRef::first(dice.pick(&EffectType::ALL));
    let now = rig.now();
    let mut control = |control| rig.runner.control(control, now);
    match dice.roll(50) {
        0 => rig.act(Action::StopAll),
        1 => rig.act(Action::Panic),
        2 => rig.act(Action::FadeAll),
        3 => rig.act(Action::ResetShow),
        4 => rig.act(Action::Oops),
        5 => rig.act(Action::LoadAt(cue, ms)),
        6 => rig.act(Action::StartAt(cue, ms)),
        7 => rig.act(Action::TogglePauseAll),
        8 => rig.act(Action::ResumeAll),
        9 | 10 => rig.act(Action::TogglePauseCue(cue)),
        11 | 12 => rig.act(Action::StopCue(cue)),
        13 => rig.act(Action::FadeCue(cue)),
        14 => rig.act(Action::KeepCue(cue)),
        15 => rig.act(Action::JumpForward(cue)),
        16 => rig.act(Action::JumpEnd(cue)),
        17 => rig.act(Action::NextItem(cue)),
        18 => rig.act(Action::RestartCue(cue)),
        19..22 => control(Control::CueEffect { cue, effect, to, fade }),
        22..24 => control(Control::BusEffect { bus, effect, to, fade }),
        24 => {
            // Also one that a cue has added.
            let state = rig.runner.state(now).busses.into_iter().find(|state| state.id == bus);
            if let Some(effects) = state.map(|state| state.effects).filter(|effects| !effects.is_empty()) {
                let effect = dice.pick(&effects).id;
                rig.runner.control(Control::BusEffectOff { bus, effect, off: None }, now);
            }
        }
        25 => control(Control::BusReset { bus: Some(bus) }),
        26 => control(Control::Reset { cue, fade }),
        27 => control(Control::Volume { cue, db: -6.0, fade, relative: true }),
        28 => {
            // Undone.
            if let Some(before) = shows.pop() {
                rig.runner.set_show(before);
            }
        }
        29..31 => {
            shows.push(show.clone());
            let mut show = show;
            match show.busses.iter().position(|own| own.id == bus) {
                Some(0) => show.busses[0].effects = dice.changed(&show.busses[0].effects).into(),
                Some(i) if dice.roll(3) == 0 => drop(show.busses.remove(i)),
                Some(i) => show.busses[i].effects = dice.changed(&show.busses[i].effects).into(),
                None => show.busses.push(Bus { effects: dice.chain().into(), ..Bus::new(bus.clone(), bus) }),
            }
            rig.runner.set_show(show);
        }
        31..34 => {
            let mut edited = show.cue(cue).unwrap().clone();
            if let Some(effects) = edited.kind.effects_mut() {
                *effects = dice.changed(effects).into();
                rig.runner.live_edit(edited);
            }
        }
        34 => {
            shows.push(show.clone());
            let mut show = show;
            show.cues.retain(|own| own.id != cue);
            rig.runner.set_show(show);
        }
        35 => {
            // The output is opened again.
            let mut next = Rig::with(show, EngineConfig { reverb_cost: COST, ..EngineConfig::new(RATE, 2) });
            next.ms = rig.ms;
            next.t0 = rig.t0;
            rig.runner.carry_over(&mut next.runner);
            (rig.runner, rig.mixer) = (next.runner, next.mixer);
        }
        36 => {
            // The control thread hangs, and the queues fill up.
            let mut out = vec![0.0; 10 * 2];
            (0..dice.roll(3000)).for_each(|_| rig.mixer.process(&mut out));
        }
        37 => {
            // The audio thread does.
            for _ in 0..dice.roll(400) {
                let effect = EffectRef::first(dice.pick(&EffectType::ALL));
                let to = EffectTo::On(None);
                rig.runner.control(Control::CueEffect { cue: dice.pick(&cues), effect, to, fade }, now);
                rig.act(Action::StartCue(dice.pick(&cues)));
            }
        }
        38..41 => rig.act(Action::StartCue(cue)),
        41..44 => {
            // The state of an effect cue is edited, or taken from its targets.
            let states = show.cues.iter().filter(|cue| matches!(cue.kind, CueKind::Effect(_)));
            let Some(mut edited) = states.max_by_key(|_| dice.roll(100)).cloned() else { return };
            let theirs = show.target_chains(&edited).into_iter().find(|chain| !chain.is_empty());
            let CueKind::Effect(effect) = &mut edited.kind else { return };
            match theirs {
                Some(theirs) if dice.roll(2) == 0 => effect.take_state(theirs),
                _ => effect.chain = dice.changed(&effect.chain).into(),
            }
            dice.leave_alone(effect);
            rig.runner.live_edit(edited);
        }
        45..47 => {
            let mut edited = show.cue(cue).unwrap().clone();
            dice.set_triggers(&mut edited, &show.cues);
            rig.runner.live_edit(edited);
        }
        47 => {
            // The list of a playlist.
            let mut edited = show.clone();
            if let CueKind::Playlist(list) = &mut edited.cue_mut(cue).unwrap().kind {
                let at = dice.roll(list.items.len() + 1);
                match dice.roll(3) {
                    0 if at < list.items.len() => drop(list.items.remove(at)),
                    1 => list.items.reverse(),
                    _ => {
                        let item = PlaylistItem::new("len300.wav");
                        list.items.insert(at, item);
                    }
                }
                shows.push(show);
                rig.runner.set_show(edited);
            }
        }
        44 => {
            // Somebody looks at what is heard.
            let state = rig.runner.state(now);
            let of_cues = state
                .active
                .iter()
                .flat_map(|cue| cue.effects.iter().map(|effect| MeterOf::CueEffect(cue.cue, effect.id)));
            let of_busses = state.busses.iter().flat_map(|bus| {
                bus.effects.iter().map(|effect| MeterOf::BusEffect(bus.id.clone(), effect.id))
            });
            let of: Vec<_> = of_cues.chain(of_busses).filter(|_| dice.roll(3) == 0).collect();
            rig.runner.watch_effects(&of);
        }
        _ => rig.act(Action::Go),
    }
    if rig.runner.playhead_cue().is_none() {
        rig.act(Action::SetPlayhead(cues[0]));
    }
}

/// Three reverbs fit.
const COST: f64 = 0.05;

/// `show` with a last cue that plays on all busses, whose effects are left out where they are never twice the same: noise, and
/// the sway of a room.
fn probed(mut show: Show) -> Show {
    for bus in &mut show.busses {
        bus.effects.retain(|effect| !matches!(effect.kind, EffectKind::Reverb(_) | EffectKind::Lofi(_)));
    }
    let mut cue = sound("P", "len900.wav");
    let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
    sound.busses = BUSSES.map(|bus| BusSend { bus: bus.into(), level_db: -6.0 }).to_vec();
    show.cues.push(cue);
    show
}

/// Everything is over, and as at the start.
fn is_as_new(rig: &mut Rig, seed: u64) {
    let state = rig.runner.state(rig.now());
    assert!(
        state.active.is_empty() && state.tails.is_empty() && state.fading.is_empty(),
        "{seed}: {state:?}"
    );
    assert!(rig.runner.is_quiet(), "{seed}");
    assert_eq!(rig.mixer.active_voices(), 0, "{seed}");
    assert!(rig.render(500).iter().all(|&sample| sample == 0.0), "{seed}: something is still heard");
    // What cues have made of the busses is gone with a reset.
    rig.act(Action::ResetShow);
    rig.run(50);
    let busses = rig.runner.state(rig.now()).busses;
    assert!(busses.iter().flat_map(|bus| &bus.effects).all(|effect| !effect.differs), "{seed}: {busses:?}");
    // The engine has the effects of the busses as they are in the show, too: they sound as in a program just started.
    let probe = probed(rig.runner.show().clone());
    let mut new = Rig::with(probe.clone(), EngineConfig { reverb_cost: COST, ..EngineConfig::new(RATE, 2) });
    let before = rig.runner.show().clone();
    rig.runner.set_show(probe);
    let [heard, wanted] = [&mut *rig, &mut new].map(|rig| {
        // (As long as a gate that was switched on may stay open.)
        rig.run(12_000);
        rig.act(Action::StartCue(rig.runner.show().cues.last().unwrap().id));
        rig.render(1000)
    });
    let differs = heard.iter().zip(&wanted).position(|(heard, wanted)| (heard - wanted).abs() > 1e-3);
    assert_eq!(differs.map(|at| (at, heard[at], wanted[at])), None, "{seed}: {:?}", rig.runner.show().busses);
    rig.act(Action::StopAll);
    rig.run(100);
    rig.runner.set_show(before);
    // As many reverbs fit as ever: none is counted that is gone.
    let before = rig.runner.show().clone();
    let mut show = before.clone();
    let dry = |i: i32| sound(&format!("R{i}"), "len300.wav");
    show.cues = (0..4).map(dry).collect();
    for cue in &mut show.cues {
        let reverb = Reverb { decay: 0.2, ..Reverb::default() };
        *cue.kind.effects_mut().unwrap() = vec![Effect::new(EffectKind::Reverb(reverb))].into();
    }
    let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    rig.runner.set_show(show);
    rig.runner.take_notices();
    for (i, id) in ids.into_iter().enumerate() {
        rig.act(Action::StartCue(id));
        let refused = rig.runner.take_notices();
        let refused = refused.iter().filter(|notice| matches!(notice, Notice::TooManyReverbs { .. })).count();
        assert_eq!(refused, usize::from(i == 3), "{seed}: reverb {i}");
    }
    rig.act(Action::StopAll);
    rig.run(100);
    rig.runner.set_show(before);
}

/// One more cue, whose echoes hardly get quieter, to all busses as they are now; then nothing until the longest tail is
/// over, that of the cue and after it those of the busses.
fn let_ring_out(rig: &mut Rig) {
    rig.act(Action::StopAll);
    rig.run(100);
    let before = rig.runner.show().clone();
    let mut show = before.clone();
    let mut cue = sound("E", "len300.wav");
    let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
    let endless = Delay { time: 0.7, feedback: 0.95, wet: 1.0, ..Delay::default() };
    sound.effects = vec![Effect::new(EffectKind::Delay(endless))].into();
    sound.busses = BUSSES.map(|bus| BusSend { bus: bus.into(), level_db: 0.0 }).to_vec();
    let id = cue.id;
    show.cues.push(cue);
    rig.runner.set_show(show);
    rig.act(Action::StartCue(id));
    rig.run(20_000);
    assert!(!rig.runner.is_quiet());
    rig.run(41_000);
    rig.runner.set_show(before);
}

/// Plays `rounds` parts of a show of `seed`, each ended by STOP ALL, a fade of all, or in silence after a last
/// sound. Seconds played.
fn play(seed: u64, rounds: usize) -> f64 {
    let mut dice = Dice::new(seed);
    let show = show(&mut dice);
    let show = if seed % 2 == 1 { timecode::sprinkled(show, seed) } else { show };
    let config = EngineConfig { reverb_cost: COST, max_voices: 24, ..EngineConfig::new(RATE, 2) };
    let mut rig = Rig::with(show, config);
    let mut shows = Vec::new();
    for _ in 0..rounds {
        for _ in 0..40 {
            for _ in 0..1 + dice.roll(3) {
                meddle(&mut rig, &mut dice, &mut shows);
            }
            if dice.roll(20) == 0 {
                let out = LtcOut { channel: Some(1 + dice.roll(3)), ..LtcOut::default() };
                let now = rig.now();
                rig.runner.test_timecode((dice.roll(2) == 0).then_some(out), now);
            }
            shows.truncate(5);
            let ms = 10 * (1 + dice.roll(60) as u64);
            let heard = rig.render(ms);
            assert!(heard.iter().all(|sample| sample.is_finite() && sample.abs() <= 1.0), "{seed}");
            let state = rig.runner.state(rig.now());
            drop(rig.runner.take_taps());
            assert!(state.busses.iter().all(|bus| bus.effects.len() <= MAX_EFFECTS), "{seed}");
            let effects = state.active.iter().flat_map(|cue| &cue.effects);
            for effect in effects.chain(state.busses.iter().flat_map(|bus| &bus.effects)) {
                let values = effect.values.iter();
                let fit = values.clone().all(|value| {
                    let (min, max) = value.value.range().into_inner();
                    (min - max.abs() * 1e-3..=max + max.abs() * 1e-3).contains(&value.now)
                });
                assert!(fit && (0.0..=1.0).contains(&effect.share), "{seed}: {effect:?}");
            }
            rig.runner.take_meters();
            rig.runner.take_notices();
        }
        // (What is left of a full queue is told first.)
        rig.run(50);
        match dice.roll(5) {
            0 => let_ring_out(&mut rig),
            1 | 2 => rig.act(Action::StopAll),
            _ => rig.act(Action::FadeAll),
        }
        rig.run(6000);
        is_as_new(&mut rig, seed);
    }
    rig.ms as f64 / 1000.0
}

/// What runs after each 10 ms of a show of `seed` without effect cues, `wet` or without its effects, whatever is started,
/// stopped, paused and faded meanwhile.
fn course(seed: u64, wet: bool) -> Vec<Vec<(String, Option<usize>)>> {
    let mut dice = Dice::new(seed);
    let mut show = show(&mut dice);
    let is_effect = |cue: &Cue| matches!(cue.kind, CueKind::Effect(_));
    show.cues.retain(|cue| !is_effect(cue));
    for cue in &mut show.cues {
        cue.change_triggers(&mut |trigger| {
            if trigger.own_cue().is_some_and(is_effect) {
                trigger.starts = None;
            }
        });
    }
    if !wet {
        let mut dry = |cue: &mut Cue| {
            if let Some(effects) = cue.kind.effects_mut() {
                effects.clear();
            }
        };
        show.cues.iter_mut().for_each(|cue| cue.visit_mut(&mut dry));
        show.busses.iter_mut().for_each(|bus| bus.effects.clear());
    }
    let cues: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    let mut rig = Rig::with(show, EngineConfig { max_voices: 256, ..EngineConfig::new(RATE, 2) });
    let mut course = Vec::new();
    for _ in 0..60 {
        let cue = dice.pick(&cues);
        match dice.roll(12) {
            0 => rig.act(Action::StopAll),
            1 => rig.act(Action::FadeAll),
            2 => rig.act(Action::StopCue(cue)),
            3 => rig.act(Action::FadeCue(cue)),
            4 => rig.act(Action::JumpEnd(cue)),
            5 => rig.act(Action::NextItem(cue)),
            6..9 => rig.act(Action::StartCue(cue)),
            _ => rig.act(Action::Go),
        }
        for _ in 0..1 + dice.roll(60) {
            rig.run(10);
            let state = rig.runner.state(rig.now());
            let running = state.active.iter().map(|cue| (cue.cue, cue.item.map(|item| item.index)));
            let waiting = state.waiting.iter().map(|cue| (cue.cue, None));
            let number = |cue| {
                let cue = rig.runner.show().cue(cue).unwrap();
                format!("{}{}", cue.number, cue.title)
            };
            let named = running.chain(waiting).map(|(cue, item)| (number(cue), item));
            // (Of those that begin in the same callback, which comes first is up to the order of the engine's events.)
            let mut named: Vec<_> = named.collect();
            named.sort();
            course.push(named);
        }
    }
    course
}

// (In the last four a cue ends in the very callback in which the end of another sets off a fade of all, a stop or a
// start.)
#[test]
fn whatever_is_done_all_comes_when_it_would_without_effects() {
    for seed in (0..41).chain([271, 863, 1523, 2041]) {
        let (wet, dry) = (course(seed, true), course(seed, false));
        assert!(dry.iter().any(|running| !running.is_empty()), "{seed}");
        let other = wet.iter().zip(&dry).position(|(wet, dry)| wet != dry);
        assert_eq!(other.map(|at| (at, &wet[at], &dry[at])), None, "{seed}");
    }
}

#[test]
fn anything_done_in_any_order_leaves_nothing_behind() {
    for seed in 0..12 {
        play(seed, 2);
    }
}

/// The same for many hours: `cargo test --release -p jq-core long_show -- --ignored --nocapture`.
#[test]
#[ignore = "takes minutes"]
fn a_long_show_leaves_nothing_behind() {
    let began = Instant::now();
    let (mut played, mut seed) = (0.0, 1000);
    while began.elapsed() < Duration::from_secs(150) {
        played += play(seed, 20);
        seed += 1;
    }
    println!("{:.1} h in {} shows", played / 3600.0, seed - 1000);
}
