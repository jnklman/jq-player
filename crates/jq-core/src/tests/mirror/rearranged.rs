//! Playlists whose list is edited while they play on two computers.

use super::super::rearranged::edited;
use super::*;

type Edit = fn(&mut Vec<PlaylistItem>);

const EDITS: [Edit; 7] = [
    |items| items.push(PlaylistItem::new("len700.wav")),
    |items| items.insert(0, PlaylistItem::new("len700.wav")),
    |items| drop(items.pop()),
    |items| drop(items.remove(0)),
    |items| drop(items.remove(1)),
    |items| items.swap(0, 1),
    |items| items.rotate_right(1),
];

fn list(shuffle: Shuffle, gap: f64) -> Cue {
    let mut list = playlist("1", &["len400.wav", "len500.wav", "len600.wav"], gap, true);
    let CueKind::Playlist(items) = &mut list.kind else { unreachable!() };
    items.shuffle = shuffle;
    list
}

fn rearrange(pair: &mut Pair, edit: Edit) {
    pair.set_show(edited(pair.lead.runner.show(), edit));
}

/// Nothing is told of an edit but the show: both go on alike by themselves, also if one of them is an item behind just
/// then, and so do commands.
#[test]
fn both_go_on_alike_after_an_edit() {
    for shuffle in [Shuffle::Off, Shuffle::PerStart, Shuffle::PerPass] {
        for edit in EDITS {
            for ms in [2000, 1500 + 380, 1500 + 400] {
                let mut pair =
                    Pair::with(Show { cues: vec![list(shuffle, 0.0)], ..Show::default() }, Way::Constant(30));
                pair.loads_at_once = true;
                pair.act(Action::Go);
                pair.run(ms);
                rearrange(&mut pair, edit);
                pair.agree_after(700);
                pair.act(Action::NextItem(pair.id("1")));
                pair.agree_after(100);
                pair.act(Action::JumpForward(pair.id("1")));
                for _ in 0..20 {
                    pair.agree_after(100);
                }
                assert!(pair.unlike().is_empty(), "{:?}", pair.unlike());
            }
        }
    }
}

/// One that joins after an edit, in an item or in a gap, comes to the same place, pass and order, and stays there through
/// another edit.
#[test]
fn one_joins_after_an_edit() {
    for shuffle in [Shuffle::Off, Shuffle::PerPass] {
        for (i, edit) in EDITS.into_iter().enumerate() {
            for ms in [2200, 2100 + 1150] {
                let mut pair = Pair::deaf(vec![list(shuffle, 0.2)]);
                pair.loads_at_once = true;
                pair.act(Action::Go);
                pair.run(ms);
                let show = edited(pair.lead.runner.show(), edit);
                pair.lead.runner.set_show(show.clone());
                pair.beside.runner.set_show(show);
                // (Until an item plays that is in the list: one that was taken out cannot be started there.)
                pair.run(1000);
                pair.join();
                pair.run(20);
                pair.settle();
                pair.is_same();
                pair.goes_on(2500);
                rearrange(&mut pair, EDITS[(i + 1) % EDITS.len()]);
                pair.run(700);
                pair.goes_on(2500);
            }
        }
    }
}

/// While the first still plays an item that was taken out, the next one is not brought to its place on the other.
#[test]
fn the_step_after_an_item_taken_out_is_not_that_item() {
    let mut pair = Pair::new(vec![list(Shuffle::Off, 0.0)]);
    pair.loads_at_once = true;
    pair.act(Action::Go);
    pair.run(1500 + 600);
    rearrange(&mut pair, |items| drop(items.remove(1)));
    pair.run(100);
    let (at, now) = (pair.lead.now(), pair.beside.now());
    let snapshot = repair::sent(&pair.lead.runner.snapshot(at));
    pair.beside.runner.compare(&snapshot, now - at, now);
    // The other is an item further.
    pair.beside.runner.handle(Action::NextItem(pair.id("1")), now);
    pair.beside.run(50);
    assert_eq!(item(&pair.beside), Some((1, 2)));
    let (at, now) = (pair.lead.now(), pair.beside.now());
    let snapshot = repair::sent(&pair.lead.runner.snapshot(at));
    assert!(pair.beside.runner.offsets_to(&snapshot, now.saturating_duration_since(at), now).is_empty());
}

/// Commands that were done before an edit but not taken yet go over the line after the show.
#[test]
fn a_command_just_before_an_edit_is_heard_of_after_it() {
    for shuffle in [Shuffle::Off, Shuffle::PerPass] {
        for edit in EDITS {
            for action in [Action::NextItem, Action::JumpForward, Action::VolumeDown] {
                let mut pair =
                    Pair::with(Show { cues: vec![list(shuffle, 0.0)], ..Show::default() }, Way::Constant(30));
                pair.loads_at_once = true;
                pair.act(Action::Go);
                pair.run(1500 + 600);
                let show = edited(pair.lead.runner.show(), edit);
                pair.lead.act(action(pair.id("1")));
                pair.lead.runner.set_show(show.clone());
                let before = Before::of(&pair.lead);
                pair.queue(Sent::Show(Box::new(show), before));
                pair.send();
                for _ in 0..30 {
                    pair.agree_after(100);
                }
                assert!(pair.unlike().is_empty(), "{:?}", pair.unlike());
            }
        }
    }
}
