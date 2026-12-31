//! Triggers of the items of a playlist: their passes are those of the playlist, and only the item that plays starts anything.

use super::own::has;
use super::*;

/// A playlist, heard on the left, whose items have these triggers.
fn tracks(number: &str, items: Vec<(&str, Vec<Mark>)>, gap: f64, looping: bool) -> Cue {
    let files: Vec<&str> = items.iter().map(|(file, _)| *file).collect();
    let mut list = playlist(number, &files, gap, looping);
    change(&mut list, |list| {
        list.pan = -1.0;
        for (item, (_, marks)) in list.items.iter_mut().zip(items) {
            item.marks = marks;
        }
    });
    list
}

fn change(cue: &mut Cue, change: impl FnOnce(&mut PlaylistCue)) {
    let CueKind::Playlist(list) = &mut cue.kind else { panic!("a playlist") };
    change(list);
}

/// The frames at which the left side begins to sound, and the right.
fn both_begin(rig: &mut Rig, frames: usize, length: usize) -> [Vec<usize>; 2] {
    let mut out = vec![0.0; length * 2];
    let mut found = [Vec::new(), Vec::new()];
    let mut sounds = [false; 2];
    for callback in 0..frames.div_ceil(length) {
        rig.mixer.process(&mut out);
        for (i, frame) in out.chunks(2).enumerate() {
            for side in [0, 1] {
                let heard = frame[side] != 0.0;
                if heard && !sounds[side] {
                    found[side].push(callback * length + i);
                }
                sounds[side] = heard;
            }
        }
        rig.ms += length as u64;
        let now = rig.now();
        rig.runner.tick(now);
    }
    found
}

fn item_of(rig: &Rig, list: CueId) -> Option<ItemState> {
    rig.runner.state(rig.now()).active.into_iter().find(|a| a.cue == list)?.item
}

/// The items (their places in the list) that play within `ms`, each with the cues that begin meanwhile.
fn played(rig: &mut Rig, list: CueId, ms: u64) -> Vec<(usize, Vec<String>)> {
    let mut found: Vec<(usize, Vec<String>)> = Vec::new();
    let (mut playing, mut before) = (None, Vec::new());
    for _ in 0..ms / 10 {
        rig.run(10);
        let item = item_of(rig, list);
        if let Some(item) = item.filter(|item| playing != Some(item.index)) {
            playing = Some(item.index);
            found.push((item.file, Vec::new()));
        }
        let active = rig.active();
        if let Some((_, begun)) = found.last_mut() {
            begun.extend(active.iter().filter(|cue| *cue != "1" && !before.contains(*cue)).cloned());
        }
        before = active;
    }
    found
}

#[test]
fn what_an_item_starts_begins_on_its_frame() {
    for length in LENGTHS {
        let (hit, late) = (right("2", "len50.wav"), right("4", "len50.wav"));
        let first = vec![starts(0.15, &hit), has(0.3, right("3", "len50.wav"))];
        let list =
            tracks("1", vec![("len400.wav", first), ("len500.wav", vec![starts(0.27, &late)])], 0.1, false);
        let mut rig = armed(vec![list, hit, late]);
        rig.act(Action::Go);
        // All that comes later has been asked for by now, and the clock here does not wait for the loader thread.
        rig.runner.finish_loading();
        let [items, begun] = both_begin(&mut rig, 1300, length);
        assert_eq!(items.len(), 2, "callbacks of {length}");
        let wanted = [items[0] + 150, items[0] + 300, items[1] + 270];
        assert_eq!(begun, wanted, "callbacks of {length}");
        assert_eq!(not_armed_warnings(&mut rig), []);
        assert!(rig.runner.is_idle(), "{:?}", rig.active());
    }
}

/// With parts and a start of its own it goes by the item's cue time.
#[test]
fn an_item_with_parts_and_a_start_has_its_own_time() {
    let hit = right("2", "len20.wav");
    let marks = vec![starts(0.05, &hit), starts(0.3, &hit)];
    let mut list = tracks("1", vec![("len2000.wav", marks)], 0.0, false);
    change(&mut list, |list| {
        list.items[0].parts = vec![Part::file(1.0, 1.2), Part::file(0.4, 0.8)];
        list.items[0].overrides.start = 0.1;
    });
    let mut rig = armed(vec![list, hit]);
    rig.act(Action::Go);
    assert_eq!(begins(&mut rig, 700, 10), [200]);
}

#[test]
fn passes_are_those_of_the_playlist() {
    let items = |second: &Cue, every: &Cue| {
        vec![
            ("len100.wav", vec![starts_on(0.05, second.id, Passes::only([2, 4]))]),
            ("len100.wav", vec![starts(0.05, every)]),
        ]
    };
    let (second, every) = (right("2", "len20.wav"), right("3", "len20.wav"));
    let list = tracks("1", items(&second, &every), 0.0, true);
    let id = list.id;
    let mut rig = armed(vec![list, second.clone(), every.clone()]);
    rig.act(Action::Go);
    let seen = played(&mut rig, id, 900);
    let begun: Vec<&[String]> = seen.iter().map(|(_, begun)| begun.as_slice()).collect();
    let (none, two, three): (&[String], _, _) = (&[], ["2".to_owned()], ["3".to_owned()]);
    assert_eq!(begun[..8], [none, &three, &two, &three, none, &three, &two, &three]);

    // Of one that does not repeat they do not count.
    let list = tracks("1", items(&second, &every), 0.0, false);
    let id = list.id;
    let mut rig = armed(vec![list, second, every]);
    rig.act(Action::Go);
    assert_eq!(played(&mut rig, id, 400), [(0, two.to_vec()), (1, three.to_vec())]);
}

/// Shuffled, also anew for each pass, an item counts the passes of the playlist, wherever in them it plays.
#[test]
fn shuffled_items_count_the_same_passes() {
    for (shuffle, seed) in
        [Shuffle::PerStart, Shuffle::PerPass].into_iter().flat_map(|s| [(s, 1), (s, 2), (s, 3)])
    {
        let hits: Vec<Cue> = (0..4).map(|i| right(&(10 + i).to_string(), "len20.wav")).collect();
        // Item 0 on every pass, 1 on the first, 2 on the second …
        let passes = |i: u32| if i == 0 { Passes::Every } else { Passes::only([i]) };
        let marks = |i: usize| vec![starts_on(0.03, hits[i].id, passes(i as u32))];
        let mut list = tracks("1", (0..4).map(|i| ("len80.wav", marks(i))).collect(), 0.0, true);
        change(&mut list, |list| list.shuffle = shuffle);
        let id = list.id;
        let mut rig = Rig::new(std::iter::once(list).chain(hits.clone()).collect());
        rig.runner.seed_shuffle(seed);
        rig.wait_armed(id);
        rig.act(Action::Go);
        let seen = played(&mut rig, id, 1500);
        assert!(seen.len() > 12, "{seen:?}");
        for (step, (file, begun)) in seen[..12].iter().enumerate() {
            let on = *file == 0 || step / 4 + 1 == *file;
            let wanted: Vec<String> = on.then(|| hits[*file].number.clone()).into_iter().collect();
            assert_eq!(*begun, wanted, "{shuffle:?} {seed}, step {step}: {seen:?}");
        }
    }
}

/// An item that is skipped starts nothing any more, also not while it fades out; the next one does, on the right pass.
#[test]
fn a_skipped_item_starts_nothing_more() {
    for fade in [0.0, 0.2] {
        let hits: Vec<Cue> = ["2", "3", "4"].map(|number| right(number, "len50.wav")).to_vec();
        let first = vec![starts(0.05, &hits[0]), starts(0.2, &hits[1])];
        let second = vec![starts_on(0.1, hits[2].id, Passes::only([2]))];
        let mut list = tracks("1", vec![("len600.wav", first), ("len600.wav", second)], 0.0, true);
        change(&mut list, |list| list.fade_out = fade);
        let id = list.id;
        let mut rig = armed(std::iter::once(list).chain(hits).collect());
        rig.act(Action::Go);
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.extend(played(&mut rig, id, 150));
            rig.act(Action::NextItem(id));
            rig.run((fade * 1000.0) as u64);
        }
        let begun: Vec<String> = seen.into_iter().flat_map(|(_, begun)| begun).collect();
        assert_eq!(begun, ["2", "2", "4"], "a fade of {fade}");
    }
}

/// Where one item gives way to the next: what the first told ahead still comes on its frame, next to what the second starts
/// at once, and with an effect ringing on past its end it starts nothing more.
#[test]
fn both_items_start_theirs_where_one_gives_way_to_the_next() {
    for rings in [false, true] {
        let (last, first) = (right("2", "len20.wav"), wait("3", 0.05));
        let items =
            vec![("len300.wav", vec![starts(0.28, &last)]), ("len300.wav", vec![starts(0.0, &first)])];
        let mut list = tracks("1", items, 0.0, true);
        if rings {
            let delay = Effect::new(EffectKind::new(EffectType::Delay, false));
            change(&mut list, |list| list.effects = vec![delay].into());
        }
        let id = list.id;
        let mut rig = armed(vec![list, last, first]);
        rig.act(Action::Go);
        let begun = begins(&mut rig, 299, 1);
        assert_eq!(begun, [280], "rings: {rings}");
        let mut waits = 0;
        for _ in 0..25 {
            let before = rig.runner.state(rig.now()).fading.len();
            rig.run(10);
            waits += usize::from(rig.runner.state(rig.now()).fading.len() > before);
        }
        assert_eq!((waits, rig.runner.state(rig.now()).tails.is_empty()), (1, !rings));
        assert_eq!(item_of(&rig, id).map(|item| item.index), Some(1));
        rig.act(Action::StopAll);
    }
}

/// Files of what triggers start come with the item that has them, not with the playlist.
#[test]
fn only_what_the_item_and_the_next_one_start_is_loaded() {
    let hits: Vec<Cue> = (0..3).map(|i| right(&(2 + i).to_string(), &format!("len{}.wav", 60 + i))).collect();
    let items = hits.iter().map(|hit| ("len300.wav", vec![starts(0.25, hit)])).collect();
    let mut cues = vec![tracks("1", items, 0.0, false)];
    // (Out of reach of the playhead.)
    cues.extend((0..5).map(|i| sound("x", &format!("len{}.wav", 100 + i))));
    cues.extend(hits.clone());
    let mut rig = Rig::new(cues);
    let loaded = |rig: &mut Rig| {
        rig.run(20);
        rig.runner.finish_loading();
        hits.iter().map(|hit| rig.runner.is_armed(hit.id)).collect::<Vec<_>>()
    };
    rig.wait_armed(hits[0].id);
    assert_eq!(loaded(&mut rig), [true, false, false]);
    rig.act(Action::Go);
    assert_eq!(loaded(&mut rig), [true, true, false]);
    rig.run(300);
    assert_eq!(loaded(&mut rig)[1..], [true, true]);
}

#[test]
fn edits_of_the_list_count_while_it_plays() {
    let hits: Vec<Cue> = ["2", "3", "4"].map(|number| right(number, "len50.wav")).to_vec();
    let items = vec![
        ("len400.wav", vec![starts(0.1, &hits[0]), starts(0.3, &hits[1])]),
        ("len300.wav", vec![starts(0.1, &hits[2])]),
    ];
    let list = tracks("1", items, 0.0, false);
    let id = list.id;
    let run = |edit: &dyn Fn(&mut PlaylistCue)| {
        let mut rig = armed(std::iter::once(list.clone()).chain(hits.clone()).collect());
        rig.act(Action::Go);
        rig.run(150);
        let mut show = rig.runner.show().clone();
        change(show.cue_mut(id).unwrap(), edit);
        rig.runner.set_show(show);
        let seen = played(&mut rig, id, 700);
        seen.into_iter().flat_map(|(_, begun)| begun).collect::<Vec<_>>()
    };
    // (The first is over by then, or right at it.)
    let after =
        |edit: &dyn Fn(&mut PlaylistCue)| run(edit).into_iter().filter(|cue| *cue != "2").collect::<Vec<_>>();
    assert_eq!(after(&|_| {}), ["3", "4"]);
    let what = CueStart::Link(hits[2].id);
    let starts_other = |list: &mut PlaylistCue| {
        list.items[0].marks[1].as_trigger_mut().unwrap().starts = Some(what.clone());
    };
    assert_eq!(after(&starts_other), ["4", "4"], "what it starts counts at once");
    assert_eq!(after(&|list| list.items[0].marks.truncate(1)), ["4"]);
    // Turned round, the one that plays goes on with its own, and is the last one then; taken out it starts nothing more.
    assert_eq!(after(&|list| list.items.reverse()), ["3"]);
    assert!(!after(&|list| drop(list.items.remove(0))).contains(&"3".to_owned()));
    assert_eq!(after(&|list| list.items[1].marks[0].at = 0.05), ["3", "4"], "the next one as it is then");
}

/// Loaded at a time, no pass is left out that starts something.
#[test]
fn a_load_at_a_time_counts_every_pass() {
    let (third, every) = (right("2", "len900.wav"), wait("3", 0.05));
    let items = vec![
        ("len100.wav", vec![starts(0.04, &every)]),
        ("len200.wav", vec![starts_on(0.1, third.id, Passes::only([3, 40]))]),
    ];
    let list = tracks("1", items, 0.0, true);
    let id = list.id;
    // Third pass: 600 to 900, what it starts from 800 to 1700; the 40th: from 11 900 on.
    for (ms, runs) in [(750, false), (1200, true), (2000, false), (12_300, true), (13_000, false)] {
        let mut rig = armed(vec![list.clone(), third.clone(), every.clone()]);
        know_lengths(&mut rig, &["len100.wav", "len200.wav", "len900.wav"]);
        rig.act(Action::StartAt(id, ms));
        rig.run(10);
        assert_eq!(rig.active().contains(&"2".to_owned()), runs, "at {ms}");
        assert_eq!(item_of(&rig, id).unwrap().index, usize::from((ms + 10) % 300 >= 100));
    }
}

/// Stopped and brought back by an oops, an item does what is still to come once, and nothing again.
#[test]
fn an_item_brought_back_goes_on_with_its_triggers() {
    for stopped in (0..=1100).step_by(50) {
        let sent = midi("2");
        let marks = |at: [f64; 2]| at.map(|at| starts_on(at, sent.id, Passes::only([1]))).to_vec();
        let items = vec![("len500.wav", marks([0.2, 0.4])), ("len500.wav", marks([0.2, 0.4]))];
        let list = tracks("1", items, 0.0, true);
        let mut rig = armed(vec![list, stop_cue("3", Targets::All(AllKeyword::All)), sent]);
        let recorder = devices::MidiRecorder::default();
        rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
        rig.act(Action::Go);
        rig.run(stopped);
        rig.act(Action::Go);
        rig.run(50);
        let before = recorder.count();
        rig.act(Action::Oops);
        assert_eq!(rig.active(), ["1"], "at {stopped}");
        rig.run(1200);
        assert_eq!(recorder.count(), 4, "stopped at {stopped}, {before} sent by then");
    }
}
