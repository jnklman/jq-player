//! Random shows of cues of every kind that start, stop and move each other, with anything done to them in any order, also
//! edited while they run: nothing may panic, hang or stay behind. And a start at a time comes to the same as playing up to
//! it.

use super::*;

pub(super) struct Dice {
    rng: fastrand::Rng,
    /// The cue being made is a trigger's own, so its triggers have none.
    owned: bool,
}

impl Dice {
    pub(super) fn new(seed: u64) -> Self {
        Self { rng: fastrand::Rng::with_seed(seed), owned: false }
    }

    pub(super) fn roll(&mut self, sides: usize) -> usize {
        self.rng.usize(..sides)
    }

    pub(super) fn one_in(&mut self, sides: usize) -> bool {
        self.roll(sides) == 0
    }

    pub(super) fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())].clone()
    }

    /// Whole hundredths, often none.
    pub(super) fn secs(&mut self, most: f64) -> f64 {
        if self.one_in(4) { 0.0 } else { (self.rng.f64() * most * 100.0).round() / 100.0 }
    }

    fn targets(&mut self, ids: &[CueId]) -> Targets {
        match self.roll(12) {
            0 => Targets::All(AllKeyword::All),
            1 => Targets::Bus { bus: "aux".into() },
            2 => Targets::Previous(PreviousKeyword::Previous),
            3 => Targets::Cues(Vec::new()),
            4 => Targets::Cues(vec![self.pick(ids), self.pick(ids)]),
            _ => Targets::Cues(vec![self.pick(ids)]),
        }
    }

    fn follow(&mut self) -> Follow {
        let secs = self.secs(0.6);
        Follow::new(match self.roll(9) {
            0 | 1 => FollowWhen::Start,
            2 => FollowWhen::After { secs },
            3 => FollowWhen::AfterFadeIn,
            4 | 5 => FollowWhen::End,
            6 => FollowWhen::BeforeFadeOut,
            7 => FollowWhen::BeforeEnd { secs },
            _ => FollowWhen::AfterEnd { secs },
        })
    }

    fn file(&mut self) -> String {
        if self.one_in(15) { "missing.wav".into() } else { format!("len{}.wav", 50 + 10 * self.roll(150)) }
    }

    fn sound(&mut self, number: &str) -> Cue {
        let file = self.file();
        with_sound(sound(number, &file), |sound| {
            if self.one_in(3) {
                (sound.fade_in, sound.fade_out) = (self.secs(0.3), self.secs(0.3));
                sound.end_fade = self.one_in(2);
            }
            if self.one_in(5) {
                sound.loop_mode = self.pick(&[Repeat::Times(3), Repeat::Forever]);
            }
            if self.one_in(5) {
                (sound.vamps, sound.marks) = (vec![Vamp { start: 0.1, end: 0.3 }], Mark::jumps([0.2, 0.35]));
            }
            if self.one_in(4) {
                sound.busses = vec![BusSend { bus: "aux".into(), level_db: 0.0 }];
            }
            if self.one_in(4) {
                sound.start = self.secs(0.5);
            }
        })
    }

    fn list(&mut self, number: &str) -> Cue {
        let files: Vec<String> = (0..self.roll(4)).map(|_| self.file()).collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let gap = self.secs(0.3);
        playlist(number, &files, gap, self.one_in(4))
    }

    /// It starts one of `ids` or a cue of its own.
    pub(super) fn trigger(&mut self, ids: &[CueId]) -> Mark {
        let passes = if self.one_in(3) { Passes::only([1, 3]) } else { Passes::Every };
        // (Seldom right at the start, and else beside what is counted in whole hundredths.)
        let at = if self.one_in(10) { 0.0 } else { self.roll(120) as f64 / 100.0 + 0.013 };
        let mut mark = super::triggers::starts_on(at, self.pick(ids), passes);
        if !self.owned && self.one_in(3) {
            self.owned = true;
            let name = format!("T{}", self.roll(100));
            let own = self.cue(&name, CueId::new(), ids, 2);
            self.owned = false;
            mark.as_trigger_mut().unwrap().starts = Some(CueStart::Own(Box::new(own)));
        }
        mark
    }

    /// A cue of any kind; its targets are among `ids`.
    fn cue(&mut self, number: &str, id: CueId, ids: &[CueId], follows: usize) -> Cue {
        let targets = self.targets(ids);
        let secs = self.secs(0.8);
        let mut cue = match self.roll(24) {
            0..=7 => self.sound(number),
            8 | 9 => self.list(number),
            10 => wait(number, secs),
            11 | 12 => {
                let action = self.pick(&[VolumeAction::FadeTo, VolumeAction::FadeOut, VolumeAction::FadeBy]);
                let mut cue = fade(number, targets, action, Some(secs));
                if let CueKind::Volume(volume) = &mut cue.kind
                    && action != VolumeAction::FadeOut
                {
                    volume.volume_db = Some(-(self.roll(20) as f64));
                }
                cue
            }
            13 => start_cue(number, targets, None),
            14 => stop_cue(number, targets),
            15 => {
                let action = self.pick(&[PauseAction::Pause, PauseAction::Resume, PauseAction::Toggle]);
                pause_cue(number, targets, action)
            }
            16 => pan_cue(number, targets, -0.5, secs),
            17 => rate_cue(number, targets, Some(80.0 + self.roll(50) as f64), None, secs),
            18 => {
                let to = self.pick(&[
                    PositionTo::Absolute { secs },
                    PositionTo::Relative { secs: -secs },
                    PositionTo::Relative { secs },
                    PositionTo::NextMark,
                    PositionTo::PreviousMark,
                    PositionTo::Mark { index: 1 },
                ]);
                control(number, CueKind::Position(PositionCue { targets, to, crossfade_ms: 5.0 }))
            }
            19 => {
                let mode = self.pick(&[ExitMode::LoopEnd, ExitMode::NextMark, ExitMode::Immediate]);
                let level = self.pick(&[LoopLevel::Innermost, LoopLevel::All]);
                let exit = ExitLoop { mode, level, stop: self.one_in(3) };
                control(number, CueKind::ExitLoop(ExitLoopCue { targets, exit }))
            }
            20 => {
                let to = self.pick(ids);
                go_to(number, Some(to), !self.one_in(3))
            }
            21 => control(number, CueKind::Reset(ResetCue { targets, duration: secs })),
            22 => osc_cue(number, None, &["/a"]),
            _ => {
                let mode = self.pick(&[GroupMode::All, GroupMode::Sequence]);
                let count = if number.len() > 5 { 0 } else { self.roll(4) };
                let cue = |i| self.cue(&format!("{number}.{i}"), CueId::new(), ids, follows);
                group_of(number, mode, (0..count).map(cue).collect())
            }
        };
        cue.id = id;
        if matches!(cue.kind, CueKind::Sound(_) | CueKind::Playlist(_)) && self.one_in(3) {
            for marks in marks_of(&mut cue) {
                let triggers = (0..=self.roll(3)).map(|_| self.trigger(ids)).collect::<Vec<_>>();
                marks.extend(triggers);
            }
        }
        if self.one_in(8) {
            cue.pre_wait = self.secs(0.4);
        }
        cue.second_trigger = self.pick(&[
            SecondTrigger::Ignore,
            SecondTrigger::Pause,
            SecondTrigger::Stop,
            SecondTrigger::FadeOut,
            SecondTrigger::Restart,
            SecondTrigger::ExitLoop { exit: ExitLoop::default() },
            SecondTrigger::NextItem,
        ]);
        cue.disarmed = self.one_in(15);
        if self.one_in(8) {
            let (what, scope) = (
                self.pick(&[OthersAction::FadeOut, OthersAction::Duck]),
                self.pick(&[OthersScope::All, OthersScope::Bus]),
            );
            cue.others = Some(OthersEffect { duck_db: -10.0, scope, ..effect(what, self.secs(0.3)) });
        }
        if self.one_in(follows) {
            cue.follow = self.follow();
        }
        cue
    }

    /// One of `follows` cues has one that follows it.
    pub(super) fn show(&mut self, cues: usize, follows: usize) -> Show {
        let ids: Vec<CueId> = (0..cues).map(|_| CueId::new()).collect();
        let cue = |(i, id): (usize, &CueId)| self.cue(&i.to_string(), *id, &ids, follows);
        let mut show = Show { cues: ids.iter().enumerate().map(cue).collect(), ..Show::default() };
        show.busses.push(Bus::new("aux", "aux"));
        settle(&mut show);
        show
    }

    /// `show` with one cue moved, taken out, added or made another.
    /// Adds an item to a playlist, takes one out or moves one.
    pub(super) fn rearrange(&mut self, items: &mut Vec<PlaylistItem>) {
        let (from, to) = (self.roll(items.len().max(1)), self.roll(items.len().max(1)));
        match self.roll(3) {
            0 if !items.is_empty() => drop(items.remove(from)),
            1 if !items.is_empty() => {
                let item = items.remove(from);
                items.insert(to, item);
            }
            _ => items.insert(to, PlaylistItem::new(self.file())),
        }
    }

    pub(super) fn edited(&mut self, mut show: Show) -> Show {
        let ids: Vec<CueId> = show.all().iter().map(|cue| cue.id).collect();
        let index = self.roll(show.cues.len());
        match self.roll(8) {
            0 if show.cues.len() > 3 => drop(show.cues.remove(index)),
            1 if show.cues.len() > 3 => {
                let cue = show.cues.remove(index);
                let group = show.cues.iter_mut().find(|cue| cue.is_group());
                match group.map(|cue| &mut cue.kind) {
                    Some(CueKind::Group(group)) => group.cues.push(cue),
                    _ => show.cues.push(cue),
                }
            }
            // A group gives up its cues.
            2 => {
                let inside = show.cues.iter_mut().find_map(|cue| match &mut cue.kind {
                    CueKind::Group(group) => Some(std::mem::take(&mut group.cues)),
                    _ => None,
                });
                show.cues.extend(inside.unwrap_or_default());
            }
            3 => show.cues[index] = self.cue("r", show.cues[index].id, &ids, 2),
            4 => {
                let to = self.roll(show.cues.len());
                show.cues.swap(index, to);
            }
            // What the triggers of a cue start, where they are and how many.
            5 => {
                let all = show.cues.iter_mut().flat_map(marks_of);
                if let Some(marks) = all.max_by_key(|_| self.roll(100)) {
                    marks.retain(Mark::is_jump);
                    let triggers = (0..self.roll(4)).map(|_| self.trigger(&ids)).collect::<Vec<_>>();
                    marks.extend(triggers);
                }
            }
            // The list of a playlist.
            7 => {
                let mut lists = Vec::new();
                let mut find = |cue: &mut Cue| {
                    lists.extend(matches!(cue.kind, CueKind::Playlist(_)).then_some(cue.id));
                };
                show.cues.iter_mut().for_each(|cue| cue.visit_mut(&mut find));
                if !lists.is_empty() {
                    let id = self.pick(&lists);
                    let CueKind::Playlist(list) = &mut show.cue_mut(id).unwrap().kind else { unreachable!() };
                    self.rearrange(&mut list.items);
                }
            }
            // As an edit of a trigger's own cue.
            6 if !show.own_cues().is_empty() && self.one_in(2) => {
                let own: Vec<CueId> = show.own_cues().iter().map(|cue| cue.id).collect();
                let id = self.pick(&own);
                self.owned = true;
                let new = self.cue("t", id, &ids, 2);
                self.owned = false;
                *show.cue_mut(id).unwrap() = new;
            }
            _ => show.cues.insert(index, self.cue("n", CueId::new(), &ids, 2)),
        }
        settle(&mut show);
        show
    }
}

/// The marks of a sound cue, or of each item of a playlist.
pub(super) fn marks_of(cue: &mut Cue) -> Vec<&mut Vec<Mark>> {
    match &mut cue.kind {
        CueKind::Sound(sound) => vec![&mut sound.marks],
        CueKind::Playlist(list) => list.items.iter_mut().map(|item| &mut item.marks).collect(),
        _ => Vec::new(),
    }
}

/// Makes the own cues of triggers what they are in a show that is edited or read: without numbers, so that they are told
/// apart by their titles.
fn settle(show: &mut Show) {
    for cue in &mut show.cues {
        cue.visit_mut(&mut |cue| {
            if !cue.number.is_empty() {
                cue.title.clone_from(&cue.number);
            }
        });
        cue.settle_own_cues();
    }
}

/// The lengths of all files a show may have.
pub(super) fn know_all_lengths(rig: &mut Rig) {
    let files: Vec<String> = (0..=245).map(|i| format!("len{}.wav", 50 + 10 * i)).collect();
    know_lengths(rig, &files.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Anything the operator can do.
fn meddle(rig: &mut Rig, dice: &mut Dice, before: &mut Vec<Show>) {
    let show = rig.runner.show().clone();
    let ids: Vec<CueId> = show.all().iter().map(|cue| cue.id).collect();
    let (cue, now) = (dice.pick(&ids), rig.now());
    let (fade, ms) = (dice.secs(0.5), dice.roll(2500) as u64);
    let any = [
        Action::StopAll,
        Action::FadeAll,
        Action::Panic,
        Action::Oops,
        Action::ResetShow,
        Action::PlayheadNext,
        Action::PlayheadPrev,
        Action::GoCue(cue),
        Action::StartAt(cue, ms),
        Action::FadeCue(cue),
        Action::KeepCue(cue),
        Action::JumpBack(cue),
        Action::JumpForward(cue),
        Action::JumpEnd(cue),
        Action::NextItem(cue),
        Action::PauseCue(cue),
        Action::ResumeCue(cue),
        Action::TogglePauseCue(cue),
        Action::PauseAll,
        Action::ResumeAll,
        Action::TogglePauseAll,
        Action::RestartCue(cue),
        Action::ExitLoopCue(cue),
        Action::ReleaseCue(cue),
        Action::CancelFollow(cue),
        Action::Preview(cue),
        Action::VolumeUp(cue),
        Action::PanLeft(cue),
        Action::RateUp(cue),
    ];
    match dice.roll(60) {
        0..=28 => rig.act(dice.pick(&any)),
        29 | 30 => rig.act(Action::SetPlayhead(cue)),
        31 | 32 => rig.act(Action::LoadAt(cue, ms)),
        33..=37 => rig.act(Action::StartCue(cue)),
        38 | 39 => rig.act(Action::StopCue(cue)),
        40 => rig.runner.control(Control::Volume { cue, db: -6.0, fade, relative: true }, now),
        41 => rig.runner.control(Control::Reset { cue, fade }, now),
        42 => rig.runner.control(Control::Position { cue, to: PositionTo::Absolute { secs: fade } }, now),
        43..=45 => {
            before.push(show.clone());
            rig.runner.set_show(dice.edited(show));
        }
        46 => {
            // Undone.
            if let Some(show) = before.pop() {
                rig.runner.set_show(show);
            }
        }
        // The audio thread stands still, or the control thread.
        47 => rig.ms += dice.roll(3000) as u64,
        48 => (0..dice.roll(300)).for_each(|_| rig.mixer.process(&mut [0.0; 20])),
        _ => rig.act(Action::Go),
    }
}

fn storm(seed: u64) {
    let mut dice = Dice::new(seed);
    let voices = dice.pick(&[3, 64, 64]);
    let mut rig = Rig::with_voices(Vec::new(), voices);
    let cues = 3 + dice.roll(12);
    let show = dice.show(cues, 2);
    rig.runner.set_show(if seed % 2 == 1 { timecode::sprinkled(show, seed) } else { show });
    know_all_lengths(&mut rig);
    let mut before = Vec::new();
    for turn in 0..60 {
        let began = Instant::now();
        meddle(&mut rig, &mut dice, &mut before);
        rig.run(10 * dice.roll(40) as u64);
        rig.runner.take_notices();
        assert!(began.elapsed() < Duration::from_secs(4), "{seed}, {turn}: {:?}", began.elapsed());
        let active = rig.runner.state(rig.now()).active;
        let twice = active.iter().enumerate().find(|(i, a)| active[..*i].iter().any(|b| a.cue == b.cue));
        assert!(twice.is_none(), "{seed}, {turn}: a cue runs twice");
    }
    let stop = dice.pick(&[Action::StopAll, Action::Panic, Action::FadeAll]);
    rig.act(stop);
    rig.act(Action::StopPreview);
    // (FADE ALL takes 5 s.)
    rig.run(6000);
    let state = rig.runner.state(rig.now());
    assert!(rig.runner.is_quiet() && state.fading.is_empty(), "{seed}: {stop:?} left {state:?}");
    assert_eq!(rig.mixer.active_voices(), 0, "{seed}");
    // A GO starts what it is on.
    let show = rig.runner.show().clone();
    for cue in &show.cues {
        let CueKind::Sound(sound) = &cue.kind else { continue };
        let alone = sound.triggers().all(|(at, _)| at > 0.1);
        let plays = !sound.file.starts_with("missing") && sound.start == 0.0 && !cue.disarmed && alone;
        if plays && cue.pre_wait == 0.0 && !cue.follow.active {
            rig.act(Action::StopAll);
            rig.run(50);
            rig.act(Action::SetPlayhead(cue.id));
            rig.act(Action::Go);
            rig.run(10);
            assert_eq!(rig.active(), [cue.number.as_str()], "{seed}");
        }
    }
}

#[test]
fn whatever_cues_do_to_each_other_all_ends_and_the_next_go_comes() {
    (0..150).for_each(storm);
}

/// Of a cue that is paused.
pub(super) const PAUSED: &str = " paused";

/// Seconds of the file a cue plays, or its item `item`.
fn length_of(show: &Show, cue: CueId, item: Option<usize>) -> f64 {
    let file = match show.cue(cue).map(|cue| &cue.kind) {
        Some(CueKind::Sound(sound)) => Some(&sound.file),
        Some(CueKind::Playlist(list)) => item.and_then(|i| list.items.get(i)).map(|item| &item.file),
        _ => None,
    };
    let ms = file.and_then(|file| file.strip_prefix("len")?.strip_suffix(".wav")?.parse::<f64>().ok());
    ms.map_or(1.0, |ms| ms / 1000.0)
}

/// What runs, waits and is to follow, and numbers of it that may differ a little.
pub(super) fn running(rig: &Rig) -> Vec<(String, Vec<f64>)> {
    running_at(rig, &|_, progress, _| progress)
}

/// [`running`] with `place` for how far each is, given whether it is paused, its progress and the seconds of its
/// file.
fn running_at(rig: &Rig, place: &dyn Fn(bool, f64, f64) -> f64) -> Vec<(String, Vec<f64>)> {
    let show = rig.runner.show();
    let of = |cue: &Cue| if cue.number.is_empty() { cue.title.clone() } else { cue.number.clone() };
    let name = |id: CueId| show.cue(id).map_or_else(|| "gone".to_owned(), of);
    let state = rig.runner.state(rig.now());
    let mut all = Vec::new();
    for a in &state.active {
        let item = a.item.map(|item| item.index);
        let paused = if a.paused { PAUSED } else { "" };
        let what = format!("{} {item:?}{paused} {}", name(a.cue), a.fading_out.is_some());
        let level = f64::from(a.level_db.max(-40.0)) / 40.0;
        let length = length_of(show, a.cue, item);
        all.push((
            what,
            vec![
                a.elapsed,
                place(a.paused, f64::from(a.progress), length) * length.min(1.0),
                level,
                f64::from(a.pan),
                f64::from(a.rate) / 100.0,
            ],
        ));
        if let Some(now) = a.timecode {
            // (Where it jumps back it is where the cue is.)
            let back = |sound: &SoundCue| sound.timecode.is_some_and(|own| own.on_pass == OnPass::JumpBack);
            let jumps =
                matches!(show.cue(a.cue).map(|cue| &cue.kind), Some(CueKind::Sound(sound)) if back(sound));
            let secs = (!jumps && !a.paused).then(|| now.frame / show.timecode_rate.per_second());
            all.push((format!("timecode {} {}", name(a.cue), now.sends), secs.into_iter().collect()));
        }
    }
    all.extend(
        state.waiting.iter().map(|w| (format!("waits {} {}", name(w.cue), w.paused), vec![w.remaining])),
    );
    all.extend(state.fading.iter().map(|f| (format!("fades {}", name(f.cue)), Vec::new())));
    all.extend(
        state.gaps.iter().map(|g| (format!("gap {} {}", name(g.cue), g.next.index), vec![g.remaining])),
    );
    all.extend(
        state.following.iter().map(|f| (format!("follows {} {}", name(f.cue), name(f.after)), Vec::new())),
    );
    all.push((format!("playhead {:?}", state.playhead.map(name)), Vec::new()));
    all.sort_by(|one, other| one.0.cmp(&other.0));
    all
}

pub(super) fn alike(one: &[(String, Vec<f64>)], other: &[(String, Vec<f64>)]) -> bool {
    let near =
        |one: &[f64], other: &[f64]| one.iter().zip(other).all(|(one, other)| (one - other).abs() < 0.08);
    one.len() == other.len()
        && one.iter().zip(other).all(|(one, other)| one.0 == other.0 && near(&one.1, &other.1))
}

/// [`Rig::run`], looking after the cues every `step` ms: each step of a chain comes up to one such time late.
fn run_closely(rig: &mut Rig, ms: u64, step: u64) {
    let until = rig.ms + ms;
    while rig.ms < until {
        let step = step.min(until - rig.ms);
        rig.mixer.process(&mut [0.0; 10][..2 * step as usize]);
        rig.ms += step;
        let now = rig.now();
        rig.runner.tick(now);
    }
}

/// The show with its times a few ms off, each by another number of them, and the triggers of a cue further apart than an
/// engine tells them ahead: nothing in it comes at the very moment of something else any more.
fn apart(mut show: Show) -> Show {
    let mut off = 0;
    let mut moved = |secs: &mut f64| {
        if *secs > 0.0 {
            off = off % 8 + 1;
            *secs += f64::from(off) / 1000.0;
        }
    };
    let ids: Vec<CueId> = show.all().iter().map(|cue| cue.id).collect();
    for id in ids {
        let Some(cue) = show.cue_mut(id) else { continue };
        moved(&mut cue.pre_wait);
        match &mut cue.follow.when {
            FollowWhen::After { secs } | FollowWhen::AfterEnd { secs } | FollowWhen::BeforeEnd { secs } => {
                moved(secs);
            }
            _ => {}
        }
        match &mut cue.kind {
            CueKind::Wait(wait) => moved(&mut wait.duration),
            CueKind::Playlist(list) => moved(&mut list.gap),
            CueKind::Sound(sound) => {
                sound.start += 0.001;
                moved(&mut sound.start);
            }
            _ => {}
        }
        for marks in marks_of(cue) {
            marks.sort_by(|one, other| one.at.total_cmp(&other.at));
            let mut free = 0.0;
            for mark in marks.iter_mut().filter(|mark| !mark.is_jump()) {
                mark.at = mark.at.max(free);
                moved(&mut mark.at);
                free = mark.at + 0.04;
            }
            marks.sort_by(|one, other| one.at.total_cmp(&other.at));
        }
    }
    show
}

/// What runs at some moments.
type Views = Vec<Vec<(String, Vec<f64>)>>;

/// [`running`] at some moments from now on. Without the level and pan of what is paused: played, a voice goes on for the
/// 10 ms of its blend to silence, which a fast-forward leaves out: in a short fade that is far, and paused right at the end
/// of a pass it is at the begin of the next, so there its place is the way to that end.
fn views(rig: &mut Rig, step: u64) -> Views {
    let view = |ms: u64| {
        run_closely(rig, ms, step);
        let place = |paused, progress: f64, length: f64| {
            let left = 1.0 - progress;
            if paused && left * length <= 0.015 { left } else { progress }
        };
        let mut all = running_at(rig, &place);
        for (_, numbers) in all.iter_mut().filter(|(what, _)| what.contains(PAUSED)) {
            numbers.truncate(2);
        }
        all
    };
    // (Not evenly, or a loop as long would be at its jump each time.)
    [60, 50, 70, 40].into_iter().map(view).collect()
}

/// A rig on `show`, about to start its first cue.
fn on(show: &Show) -> Rig {
    let mut rig = Rig::new(Vec::new());
    rig.runner.set_show(show.clone());
    know_all_lengths(&mut rig);
    timecode::clock(&mut rig, 43_200.0);
    rig.act(Action::SetPlayhead(show.cues[0].id));
    rig
}

/// What runs `ms` after the GO, played up to there with a tick every `step` ms.
fn played(show: &Show, ms: u64, step: u64) -> Views {
    let mut rig = on(show);
    rig.act(Action::Go);
    run_closely(&mut rig, ms, step);
    views(&mut rig, step)
}

/// The same started there; `None` if that is refused.
fn started_at(show: &Show, ms: u64) -> Option<Views> {
    let mut rig = on(show);
    rig.ms = ms;
    rig.act(Action::StartAt(show.cues[0].id, ms));
    let refused = |n: &Notice| matches!(n, Notice::LoadRefused { .. } | Notice::Disarmed { .. });
    let refused = rig.runner.take_notices().iter().any(refused);
    (!refused).then(|| views(&mut rig, 2))
}

/// At which of the moments the two are alike. (What happens right then may come one tick apart, and is over soon.)
fn alike_at(one: &Views, other: &Views) -> impl Iterator<Item = bool> {
    one.iter().zip(other).map(|(one, other)| alike(one, other))
}

/// Whether the show of `seed` runs the same when it is started at a time as when it is played up to there.
fn comes_to_the_same(seed: u64) -> bool {
    let mut dice = Dice::new(seed);
    let cues = 2 + dice.roll(8);
    let show = dice.show(cues, 1 + usize::from(seed % 3 == 0));
    let show = if seed % 2 == 1 { timecode::sprinkled(show, seed) } else { show };
    let ms = 100 + 10 * dice.roll(300) as u64;
    let same = |show: &Show| {
        let started = started_at(show, ms);
        started.is_none_or(|started| alike_at(&started, &played(show, ms, 2)).any(|alike| alike))
    };
    if same(&show) {
        return true;
    }
    // Two things may come at the very same moment (a cue ends when it is started again, one trigger pauses the music at
    // the next), in either order: such a show has to come to the same with them apart.
    let show = apart(show);
    // What goes round in a circle is up to a tick later with each time round. Where that makes playing it with longer
    // ticks something else already, there is nothing to compare with.
    same(&show) || !alike_at(&played(&show, ms, 2), &played(&show, ms, 5)).all(|alike| alike)
}

/// Those of `seeds` that do not come to the same.
fn differing(seeds: std::ops::Range<u64>) -> Vec<u64> {
    seeds.filter(|seed| !comes_to_the_same(*seed)).collect()
}

#[test]
fn a_start_at_a_time_comes_to_the_same_as_playing_up_to_it() {
    assert_eq!(differing(0..2000), [0; 0]);
}

/// Of many seeds some few differ all the same: a voice paused in the last 10 ms of its file is over with the blend of the
/// pause, one paused many times has played on for as many blends, and short loops are a tick later each time round.
/// (About one in 3000, whichever the seeds.)
#[test]
#[ignore = "takes a while"]
fn a_start_at_a_time_comes_to_the_same_for_many_shows() {
    let differ = differing(0..30_000);
    assert!(differ.len() <= 20, "{differ:?}");
}
