//! Playlists whose list is edited while they play: the pass stays, and what comes after the item that plays comes next.

use super::triggers::{starts, starts_on};
use super::*;

type Edit = fn(&mut Vec<PlaylistItem>);

const FILES: [&str; 3] = ["len400.wav", "len500.wav", "len600.wav"];

fn new() -> PlaylistItem {
    PlaylistItem::new("len700.wav")
}

/// `show` with the items of cue "1" edited.
pub(super) fn edited(show: &Show, edit: impl FnOnce(&mut Vec<PlaylistItem>)) -> Show {
    let mut show = show.clone();
    let list = show.cues.iter_mut().find(|cue| cue.number == "1").unwrap();
    let CueKind::Playlist(list) = &mut list.kind else { panic!("not a playlist cue") };
    edit(&mut list.items);
    show
}

fn rearrange(rig: &mut Rig, edit: impl FnOnce(&mut Vec<PlaylistItem>)) {
    let show = edited(rig.runner.show(), edit);
    rig.runner.set_show(show);
}

/// The lengths (by their files) of the items that begin within `ms`, after the one that plays.
fn next_items(rig: &mut Rig, ms: u64) -> Vec<u32> {
    let mut found = Vec::new();
    let mut before = active_state(rig, "1").map(|a| a.elapsed);
    for _ in 0..ms / 10 {
        rig.run(10);
        let now = active_state(rig, "1");
        if let Some(now) = &now
            && before.is_none_or(|before| now.elapsed < before)
        {
            let list = rig.runner.show().cues.iter().find(|cue| cue.number == "1").unwrap();
            let file = list.media_files()[now.item.unwrap().file];
            found.push(file.trim_start_matches("len").trim_end_matches(".wav").parse().unwrap());
        }
        before = now.map(|now| now.elapsed);
    }
    found
}

/// Each edit made while the second item plays, on the passes 1 to 3, and what comes after that.
const EDITS: [(&str, Edit, [u32; 5]); 11] = [
    ("nothing", |_| {}, [600, 400, 500, 600, 400]),
    ("added at the end", |items| items.push(new()), [600, 700, 400, 500, 600]),
    ("the last taken out", |items| drop(items.pop()), [400, 500, 400, 500, 400]),
    ("added in front", |items| items.insert(0, new()), [600, 700, 400, 500, 600]),
    ("added before it", |items| items.insert(1, new()), [600, 400, 700, 500, 600]),
    ("added after it", |items| items.insert(2, new()), [700, 600, 400, 500, 700]),
    ("the first taken out", |items| drop(items.remove(0)), [600, 500, 600, 500, 600]),
    ("taken out itself", |items| drop(items.remove(1)), [600, 400, 600, 400, 600]),
    ("moved to the front", |items| items.swap(0, 1), [400, 600, 500, 400, 600]),
    ("moved to the end", |items| items.swap(1, 2), [400, 600, 500, 400, 600]),
    ("another moved to the front", |items| items.rotate_right(1), [600, 400, 500, 600, 400]),
];

#[test]
fn the_item_after_the_one_that_plays_comes_next_on_every_pass() {
    for (what, edit, expected) in EDITS {
        for pass in 0..3 {
            let mut rig = Rig::new(vec![playlist("1", &FILES, 0.0, true)]);
            rig.act(Action::Go);
            rig.run(pass * 1500 + 600);
            rearrange(&mut rig, edit);
            let found = next_items(&mut rig, 3400);
            assert_eq!(found[..5], expected, "{what}, pass {}", pass + 1);
        }
    }
}

#[test]
fn an_edit_in_the_gap_goes_by_the_item_that_was_played() {
    for (what, edit, expected) in EDITS {
        for pass in 0..3 {
            let mut rig = Rig::new(vec![playlist("1", &FILES, 0.2, true)]);
            rig.act(Action::Go);
            // 400, 200 of silence, 500, and 100 of silence.
            rig.run(pass * 2100 + 1200);
            assert!(rig.active().is_empty());
            rearrange(&mut rig, edit);
            let found = next_items(&mut rig, 4000);
            assert_eq!(found[..5], expected, "{what}, pass {}", pass + 1);
        }
    }
}

/// Also in one that does not repeat, and the end of the list is its end.
#[test]
fn a_list_played_once_goes_on_after_the_item_too() {
    let edits: [(Edit, &[u32]); 3] = [
        (|items| drop(items.remove(1)), &[600]),
        (|items| items.insert(0, new()), &[600]),
        (|items| items.swap(1, 2), &[]),
    ];
    for (edit, expected) in edits {
        let mut rig = Rig::new(vec![playlist("1", &FILES, 0.0, false)]);
        rig.act(Action::Go);
        rig.run(600);
        rearrange(&mut rig, edit);
        assert_eq!(next_items(&mut rig, 2000), expected);
    }
}

/// Taken out and put back by an undo, the item that plays is the one of the list again, on whatever pass.
#[test]
fn an_item_taken_out_and_put_back_is_not_played_twice() {
    for at in [0, 1, 2] {
        for pass in 0..2 {
            let mut rig = Rig::new(vec![playlist("1", &FILES, 0.0, true)]);
            rig.act(Action::Go);
            rig.run(pass * 1500 + [100, 600, 1100][at]);
            let id = id_of(&rig, "1");
            let before = rig.runner.show().clone();
            rearrange(&mut rig, |items| drop(items.remove(at)));
            assert_eq!(rig.runner.playing_item(id), None);
            rig.run(50);
            rig.runner.set_show(before);
            assert_eq!(rig.runner.playing_item(id), Some(at));
            let next = [500, 600, 400];
            assert_eq!(next_items(&mut rig, 1300)[..2], [next[at], next[(at + 1) % 3]], "{at}, {pass}");
        }
    }
    // The only one: the list was empty meanwhile.
    let mut rig = Rig::new(vec![playlist("1", &FILES[..1], 0.0, true)]);
    rig.act(Action::Go);
    rig.run(900);
    let before = rig.runner.show().clone();
    rearrange(&mut rig, Vec::clear);
    rig.runner.set_show(before);
    assert_eq!(rig.runner.playing_item(id_of(&rig, "1")), Some(0));
    assert_eq!(next_items(&mut rig, 800), [400, 400]);
}

/// Triggers on listed passes count the passes on, however long the list has become.
#[test]
fn the_pass_stays_for_triggers() {
    for (what, edit, _) in EDITS {
        let hit = with_second(sound("2", "len50.wav"), SecondTrigger::Restart);
        let mut list = playlist("1", &FILES, 0.0, true);
        let CueKind::Playlist(items) = &mut list.kind else { unreachable!() };
        // Of the last of the three, mostly still to come on this pass.
        items.items[2].marks = vec![starts_on(0.1, hit.id, Passes::only([2, 4]))];
        let every = with_second(sound("3", "len50.wav"), SecondTrigger::Restart);
        items.items[2].marks.push(starts(0.3, &every));
        let mut rig = Rig::new(vec![list, hit, every]);
        rig.act(Action::Go);
        rig.run(1500 + 600);
        rearrange(&mut rig, edit);
        let mut begun = Vec::new();
        let mut before = Vec::new();
        for _ in 0..700 {
            rig.run(10);
            let active = rig.active();
            begun.extend(active.iter().filter(|cue| *cue != "1" && !before.contains(*cue)).cloned());
            before = active;
        }
        // Each pass with the item: 2 (with the trigger), 3 (without), 4 (with), 5 (without).
        let expected: &[&str] = match what {
            "the last taken out" => &[],
            // Its place on this pass was before the item that plays.
            "moved to the end" | "another moved to the front" => &["3", "2", "3"],
            _ => &["2", "3", "3", "2", "3"],
        };
        assert_eq!(begun.get(..expected.len()).unwrap_or(&begun), expected, "{what}: {begun:?}");
    }
}

/// Shuffled, what is left of the pass is played in its order, with what was added at its end; no item is lost or doubled.
#[test]
fn a_shuffled_list_goes_on_in_its_order() {
    let names =
        |show: &Show| show.cues[0].media_files().into_iter().map(ToOwned::to_owned).collect::<Vec<String>>();
    for shuffle in [Shuffle::PerStart, Shuffle::PerPass] {
        for (what, edit, _) in EDITS {
            for seed in 0..6 {
                let mut list = playlist("1", &FILES, 0.0, true);
                if let CueKind::Playlist(list) = &mut list.kind {
                    list.shuffle = shuffle;
                }
                let id = list.id;
                let mut rig = Rig::new(vec![list]);
                rig.runner.seed_shuffle(seed);
                rig.act(Action::Go);
                // In the second item of the second pass, or near it.
                rig.run(1500 + 650);
                let (files, playing) = (names(rig.runner.show()), item(&rig).unwrap().0);
                let order =
                    rig.runner.order_of(id).unwrap().passes(usize::from(shuffle == Shuffle::PerPass), 1);
                let rest: Vec<String> =
                    order[playing + 1..].iter().map(|file| files[*file].clone()).collect();
                rearrange(&mut rig, edit);
                let now = names(rig.runner.show());
                let added = now.iter().filter(|name| !files.contains(name)).cloned();
                let rest = rest.into_iter().filter(|name| now.contains(name)).chain(added);
                let rest: Vec<u32> = rest.map(|name| name[3..6].parse().unwrap()).collect();
                let found = next_items(&mut rig, 6000);
                assert_eq!(found[..rest.len()], rest, "{what}, {shuffle:?}, {seed}");
                let mut all: Vec<u32> = now.iter().map(|name| name[3..6].parse().unwrap()).collect();
                all.sort_unstable();
                let passes = found[rest.len()..].chunks_exact(now.len());
                assert!(passes.len() >= 2);
                for pass in passes {
                    let mut pass = pass.to_vec();
                    pass.sort_unstable();
                    assert_eq!(pass, all, "{what}, {shuffle:?}, {seed}: {found:?}");
                }
            }
        }
    }
}

/// Stopped by a GO, edited, and brought back by an oops, in an item and in a gap.
#[test]
fn an_oops_after_an_edit_goes_on_as_the_list_is_now() {
    for (what, edit, expected) in EDITS {
        for (gap, ms) in [(0.0, 1500 + 600), (0.2, 2100 + 800), (0.2, 2100 + 1150)] {
            let list = playlist("1", &FILES, gap, true);
            let mut rig = Rig::new(vec![list, stop_cue("2", Targets::All(AllKeyword::All))]);
            rig.act(Action::Go);
            rig.run(ms);
            rig.act(Action::Go);
            rig.run(30);
            assert!(rig.active().is_empty());
            rearrange(&mut rig, edit);
            rig.act(Action::Oops);
            rig.run(10);
            let found = next_items(&mut rig, 4200);
            if what == "taken out itself" && ms != 2100 + 1150 {
                // There is no such item any more.
                assert!(found.is_empty(), "{found:?}");
                continue;
            }
            assert_eq!(found[..5], expected, "{what}, after {ms}");
        }
    }
}
