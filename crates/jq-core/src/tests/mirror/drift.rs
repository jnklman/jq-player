//! Two computers whose sound cards do not run alike: what is heard of the second stays with the first. How far they are apart
//! is taken from what both give out, by real time; the runners only know what comes over the line, late and unevenly.

use super::*;

/// Between two reports, in seconds.
const REPORTS: f64 = 0.25;
/// Callbacks are so long.
const CALLBACK: f64 = 0.01;

/// A computer: its engine, whose card gives out `speed` frames a second of real time, and when its show thread looks.
struct Side {
    rig: Rig,
    speed: f64,
    /// Frames of a callback.
    frames: usize,
    /// The last callback, one channel, and when it began to be heard.
    heard: Vec<f32>,
    begun: f64,
    next: f64,
    ticks: f64,
    bursts: Bursts,
}

/// When the bursts of `pulse*.wav` were heard: the middles of their energy.
#[derive(Default)]
struct Bursts {
    at: Vec<f64>,
    sum: (f64, f64),
    last: f64,
}

impl Bursts {
    fn take(&mut self, sample: f32, time: f64) {
        let energy = f64::from(sample).powi(2);
        if energy > 1e-4 {
            self.sum = (self.sum.0 + energy, self.sum.1 + energy * time);
            self.last = time;
        } else if self.sum.0 > 0.0 && time - self.last > 0.2 {
            self.at.push(self.sum.1 / self.sum.0);
            self.sum = (0.0, 0.0);
        }
    }
}

impl Side {
    fn new(show: &Show, rate: u32, ppm: f64, t0: Instant) -> Self {
        let (ctl, mixer) = engine(EngineConfig::new(rate, 2));
        let loader = Arc::new(FakeLoader::default());
        let settings = LocalSettings { go_lockout: 0.0, ..LocalSettings::default() };
        let runner = Runner::new(show.clone(), PathBuf::from("media"), settings, ctl, loader.clone());
        let rig = Rig { runner, mixer, loader, t0, ms: 0 };
        let speed = f64::from(rate) * (1.0 + ppm / 1e6);
        let frames = (f64::from(rate) * CALLBACK) as usize;
        Self {
            rig,
            speed,
            frames,
            heard: Vec::new(),
            begun: 0.0,
            next: 0.0,
            ticks: 0.0,
            bursts: Bursts::default(),
        }
    }

    /// The place in the second of `place*.wav` that is heard at `time`; `None` near its end and in a crossfade.
    fn place(&self, time: f64) -> Option<f64> {
        let at = (time - self.begun) * self.speed;
        let i = at as usize;
        let (one, next) = (f64::from(*self.heard.get(i)?), f64::from(*self.heard.get(i + 1)?));
        let place = (one + (next - one) * at.fract()) * 2.0;
        let slope = (next - one) * 2.0 * self.speed;
        ((slope - 1.0).abs() < 0.05 && (0.05..0.95).contains(&place)).then_some(place)
    }
}

struct Two {
    lead: Side,
    beside: Side,
    t0: Instant,
    time: f64,
    rng: fastrand::Rng,
    on_way: VecDeque<(f64, Sent)>,
    /// How long the way may take at most, in seconds, and how wrong the age of a report may be.
    way: f64,
    wrong: f64,
    /// Reports get through.
    reports: bool,
    reported: f64,
    /// How far the second was ahead (seconds), once a tenth of a second, and when.
    offs: Vec<(f64, f64)>,
    /// When what ran changed, on each.
    changes: [Vec<(f64, Vec<String>)>; 2],
    compared: usize,
    repaired: Vec<Repaired>,
}

impl Two {
    fn new(cues: Vec<Cue>, ppm: f64, rates: (u32, u32)) -> Self {
        let show = Show { cues, ..Show::default() };
        let t0 = Instant::now();
        let (mut lead, mut beside) = (Side::new(&show, rates.0, 0.0, t0), Side::new(&show, rates.1, ppm, t0));
        // The callbacks of the two don't come together.
        beside.next = 0.0037;
        lead.rig.runner.set_telling(Some(t0));
        let ids: Vec<CueId> = show.all().iter().filter(|cue| cue.makes_sound()).map(|cue| cue.id).collect();
        for side in [&mut lead, &mut beside] {
            for _ in 0..2000 {
                side.rig.runner.tick(t0);
                if side.rig.runner.is_armed(ids[0]) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let rng = fastrand::Rng::with_seed(7);
        Self {
            lead,
            beside,
            t0,
            time: 0.0,
            rng,
            on_way: VecDeque::new(),
            way: 0.03,
            wrong: 0.0005,
            reports: true,
            reported: 0.0,
            offs: Vec::new(),
            changes: [Vec::new(), Vec::new()],
            compared: 0,
            repaired: Vec::new(),
        }
    }

    fn now(&self) -> Instant {
        self.t0 + Duration::from_secs_f64(self.time)
    }

    fn act(&mut self, action: Action) {
        let now = self.now();
        self.lead.rig.runner.handle(action, now);
        self.send();
    }

    fn queue(&mut self, sent: Sent) {
        let last = self.on_way.back().map_or(0.0, |(at, _)| *at);
        let arrives = self.time + 0.0005 + self.rng.f64() * self.way;
        self.on_way.push_back((arrives.max(last), sent));
    }

    fn send(&mut self) {
        for told in self.lead.rig.runner.take_told() {
            self.queue(Sent::Told(Box::new(told), None));
        }
    }

    /// A millisecond of real time.
    fn step(&mut self) {
        self.time += 0.001;
        let (time, now) = (self.time, self.now());
        let mut ticked = [false; 2];
        for (i, side) in [&mut self.lead, &mut self.beside].into_iter().enumerate() {
            while side.next <= time {
                let mut out = vec![0.0; side.frames * 2];
                side.rig.mixer.process(&mut out);
                side.begun = side.next;
                side.next += side.frames as f64 / side.speed;
                side.heard.clear();
                side.heard.extend(out.iter().step_by(2));
                for (frame, sample) in side.heard.iter().enumerate() {
                    side.bursts.take(*sample, side.begun + frame as f64 / side.speed);
                }
            }
            if side.ticks <= time {
                side.rig.runner.tick(now);
                side.ticks = time + 0.002 + self.rng.f64() * 0.01;
                ticked[i] = true;
            }
        }
        if ticked[0] {
            self.send();
            if self.reports && time - self.reported >= REPORTS {
                self.reported = time;
                let snapshot = repair::sent(&self.lead.rig.runner.snapshot(now));
                self.queue(Sent::Report(Box::new(snapshot), now));
            }
        }
        if ticked[1] {
            self.receive();
        }
        for (i, side) in [&self.lead, &self.beside].into_iter().enumerate().filter(|(i, _)| ticked[*i]) {
            let runs =
                sorted(side.rig.runner.state(now).active.iter().map(|a| format!("{:?}", a.cue)).collect());
            if self.changes[i].last().is_none_or(|(_, before)| *before != runs) {
                self.changes[i].push((time, runs));
            }
        }
        // (In the middle of a callback of the first.)
        if (time * 1000.0).round() as u64 % 100 == 55
            && let (Some(lead), Some(beside)) = (self.lead.place(time), self.beside.place(time))
        {
            let off = beside - lead;
            self.offs.push((time, off - off.round()));
        }
    }

    fn receive(&mut self) {
        while self.on_way.front().is_some_and(|(at, _)| *at <= self.time) {
            let Some((_, sent)) = self.on_way.pop_front() else { return };
            let now = self.now();
            match sent {
                Sent::Told(told, _) => self.beside.rig.runner.obey(&told, now).unwrap(),
                Sent::Show(..) => unreachable!("no edits here"),
                Sent::Report(snapshot, of) => {
                    let wrong = (self.rng.f64() - 0.5) * 2.0 * self.wrong;
                    // Now and then by much more.
                    let wrong = if self.rng.u8(..) < 5 { wrong * 20.0 } else { wrong };
                    let age = Duration::from_secs_f64(((now - of).as_secs_f64() + wrong).max(0.0));
                    let compared = self.beside.rig.runner.compare(&snapshot, age, now);
                    self.compared += usize::from(compared.judged);
                    self.repaired.extend(compared.repairs.iter().map(|repair| repair.what));
                }
            }
        }
    }

    fn run(&mut self, secs: f64) {
        for _ in 0..(secs * 1000.0) as u64 {
            self.step();
        }
    }

    /// How far apart in ms from `from` on: the middle and the most.
    fn apart(&self, from: f64) -> (f64, f64) {
        typical(self.offs.iter().filter(|(at, _)| *at >= from).map(|(_, off)| off.abs()).collect())
    }

    /// The same of cues whose bursts are heard.
    fn bursts_apart(&self, from: f64) -> (f64, f64) {
        let nearest = |at: &f64| {
            let offs = self.beside.bursts.at.iter().map(|other| at - other);
            offs.min_by(|one, other| one.abs().total_cmp(&other.abs())).unwrap_or(f64::MAX)
        };
        typical(self.lead.bursts.at.iter().filter(|at| **at >= from).map(|at| nearest(at).abs()).collect())
    }

    fn known_ppm(&self) -> f64 {
        self.beside.rig.runner.known_drift() * 1e6
    }

    fn correction(&self, number: &str) -> f64 {
        self.beside.rig.runner.correction_of(id_of(&self.beside.rig, number))
    }
}

/// The middle and the most of `offs`, in ms.
fn typical(mut offs: Vec<f64>) -> (f64, f64) {
    assert!(!offs.is_empty(), "nothing was measured");
    offs.sort_by(f64::total_cmp);
    (offs[offs.len() / 2] * 1000.0, offs[offs.len() - 1] * 1000.0)
}

fn endless(number: &str, file: &str) -> Cue {
    with_sound(sound(number, file), |sound| sound.loop_mode = Repeat::Forever)
}

const SAME: (u32, u32) = (48_000, 48_000);
const OTHER: (u32, u32) = (48_000, 44_100);

/// Clocks and sample rates that differ, for `secs` each.
fn stays(secs: f64, most: f64) {
    for (ppm, rates) in [
        (0.0, SAME),
        (20.0, SAME),
        (-20.0, OTHER),
        (100.0, OTHER),
        (-100.0, SAME),
        (500.0, SAME),
        (-500.0, OTHER),
    ] {
        let mut two = Two::new(vec![endless("1", "place20.wav")], ppm, rates);
        two.act(Action::Go);
        two.run(secs);
        let (typical, worst) = two.apart(60.0);
        let (at_first, known) = (two.offs[0].1 * 1000.0, two.known_ppm());
        println!(
            "{ppm} ppm, {rates:?}: {at_first:.1} ms at first; typical {typical:.2}, worst {worst:.2} ms; known {known:.1} ppm"
        );
        assert!(worst < most, "{ppm}: {worst}");
        assert!((known - ppm).abs() < 15.0, "{ppm}: {known}");
        assert!(two.repaired.is_empty(), "{:?}", two.repaired);
    }
}

#[test]
fn a_cue_stays_with_the_other_one() {
    stays(150.0, 4.0);
}

#[test]
#[ignore = "takes minutes"]
fn a_cue_stays_with_the_other_one_for_hours() {
    stays(3.0 * 3600.0, 4.0);
}

/// On a bad line: up to 150 ms on the way, and times known to 3 ms.
#[test]
fn a_cue_stays_with_the_other_one_on_a_bad_line() {
    let mut two = Two::new(vec![endless("1", "place20.wav")], 100.0, SAME);
    (two.way, two.wrong) = (0.15, 0.003);
    two.act(Action::Go);
    two.run(240.0);
    let (typical, worst) = two.apart(90.0);
    println!("a bad line: typical {typical:.2}, worst {worst:.2} ms");
    assert!(worst < 8.0, "{worst}");
}

/// A cue with a stretcher, by the bursts that are heard of it.
#[test]
fn a_stretched_cue_stays_with_the_other_one() {
    for ppm in [0.0, 100.0, -500.0] {
        let cue = with_speed(endless("1", "pulse20.wav"), 110.0, true, 0.0);
        let mut two = Two::new(vec![cue], ppm, SAME);
        two.act(Action::Go);
        two.run(180.0);
        let (typical, worst) = two.bursts_apart(75.0);
        println!("stretched, {ppm} ppm: typical {typical:.2}, worst {worst:.2} ms");
        assert!(worst < 8.0, "{ppm}: {worst}");
        assert!(two.repaired.is_empty(), "{:?}", two.repaired);
    }
}

/// What follows a cue and a wait comes at the same moment on both, however long the first has taken, and is read at the right
/// speed from the start.
#[test]
fn what_follows_comes_at_the_same_moment() {
    let first = with_follow(sound("1", "place120.wav"), FollowWhen::End);
    let second = with_follow(wait("2", 60.0), FollowWhen::End);
    let mut two = Two::new(vec![first, second, sound("3", "place30.wav")], 500.0, SAME);
    two.act(Action::Go);
    two.run(200.0);
    two.changes.iter_mut().for_each(|changes| changes.retain(|(at, runs)| *at > 1.0 || !runs.is_empty()));
    let [lead, beside] = &two.changes;
    assert_eq!(lead.len(), beside.len(), "{lead:?}\n{beside:?}");
    let offs: Vec<f64> =
        lead.iter().zip(beside).skip(1).map(|(one, other)| (one.0 - other.0) * 1000.0).collect();
    let third = two.apart(180.0);
    println!("follows, 500 ppm: starts apart by {offs:.1?} ms; the third cue {third:.2?} ms");
    // (Either may look up to 12 ms later, and without a correction they were 90 ms apart.)
    assert!(offs.iter().all(|off| off.abs() < 25.0), "{offs:?}");
    assert!(third.1 < 25.0, "{third:?}");
    assert!(two.repaired.is_empty(), "{:?}", two.repaired);
}

/// Too far off for the speed: one crossfade, and it is there.
#[test]
fn a_cue_that_started_much_later_is_shifted() {
    let mut two = Two::new(vec![endless("1", "place20.wav")], 20.0, SAME);
    two.act(Action::Go);
    let held = two.on_way.pop_back().unwrap();
    two.on_way.push_back((held.0 + 0.09, held.1));
    two.run(0.4);
    let before = two.offs.last().unwrap().1;
    assert!(before < -0.05, "{before}");
    two.run(3.0);
    let after = two.offs.last().unwrap().1;
    println!("shifted from {:.1} to {:.2} ms", before * 1000.0, after * 1000.0);
    assert!(after.abs() < 0.01, "{after}");
    two.run(80.0);
    assert!(two.apart(40.0).1 < 4.0);
    assert!(two.repaired.is_empty(), "{:?}", two.repaired);
}

/// Taken over, or with nothing heard of the first any more, it plays at its own speed again.
#[test]
fn it_plays_at_its_own_speed_once_it_is_on_its_own() {
    for taken_over in [true, false] {
        let mut two = Two::new(vec![endless("1", "place20.wav")], 300.0, SAME);
        two.beside.rig.runner.hold_messages(true);
        two.act(Action::Go);
        two.run(60.0);
        let told = two.correction("1");
        assert!((told + 300e-6).abs() < 40e-6, "{told}");
        if taken_over {
            two.beside.rig.runner.hold_messages(false);
        }
        (two.reports, two.on_way) = (false, VecDeque::new());
        two.run(6.0);
        assert_eq!(two.correction("1"), 0.0);
        // Apart by as much as the clocks from then on.
        let from = two.offs.last().unwrap().1;
        two.run(40.0);
        let gained = two.offs.last().unwrap().1 - from;
        assert!((gained - 300e-6 * 40.0).abs() < 0.0006, "{gained}");
    }
}
