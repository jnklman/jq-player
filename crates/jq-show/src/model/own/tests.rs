use serde_json::json;

use super::*;
use crate::model::{
    Chord, ControlKind, Follow, FollowWhen, GoToCue, GroupCue, GroupMode, Mark, MidiTrigger, Passes,
    PlaylistCue, PlaylistItem, PreviousKeyword, Repeat, SceneCue, SoundCue, TriggerId, show_file_json,
};
use crate::{BoardPage, Cell, Editor, ShowError};

fn sound(file: &str) -> Cue {
    Cue { title: file.into(), ..Cue::new(CueKind::Sound(SoundCue::new(format!("{file}.wav")))) }
}

fn with_marks(cue: Cue, marks: Vec<Mark>) -> Cue {
    let CueKind::Sound(sound) = cue.kind else { panic!("a sound cue") };
    Cue { kind: CueKind::Sound(SoundCue { marks, ..sound }), ..cue }
}

/// A playlist with an item for each of these lists of marks.
fn playlist(items: Vec<Vec<Mark>>) -> Cue {
    let item = |marks| PlaylistItem { marks, ..PlaylistItem::new("track.wav") };
    let items = items.into_iter().map(item).collect();
    let list = PlaylistCue { items, looping: true, ..PlaylistCue::new(Vec::new()) };
    Cue { title: "list".into(), ..Cue::new(CueKind::Playlist(list)) }
}

fn items_of(cue: &Cue) -> &[PlaylistItem] {
    let CueKind::Playlist(list) = &cue.kind else { panic!("a playlist") };
    &list.items
}

fn items_mut(cue: &mut Cue) -> &mut Vec<PlaylistItem> {
    let CueKind::Playlist(list) = &mut cue.kind else { panic!("a playlist") };
    &mut list.items
}

fn owns(at: f64, cue: Cue) -> Mark {
    Mark::trigger(at, Some(CueStart::Own(Box::new(cue))))
}

fn links(at: f64, cue: CueId) -> Mark {
    Mark::trigger(at, Some(CueStart::Link(cue)))
}

fn group(cues: Vec<Cue>) -> Cue {
    Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues }))
}

fn fade(targets: Vec<CueId>) -> Cue {
    Cue::new(CueKind::control(ControlKind::Volume, Targets::Cues(targets)))
}

const TRIGGER: Targets = Targets::Trigger(TriggerKeyword::Trigger);

fn show(cues: Vec<Cue>) -> Show {
    Show { cues, ..Show::default() }
}

/// The ids of the own cues of `cue`, with what is in them.
fn own_ids(cue: &Cue) -> Vec<CueId> {
    with_inner(cue.own_cues()).into_iter().map(|cue| cue.id).collect()
}

fn targets(cue: &Cue) -> &[CueId] {
    let Some(Targets::Cues(ids)) = cue.kind.targets() else { panic!("chosen targets") };
    ids
}

/// What has to hold for every show.
fn check(show: &Show) {
    let mut ids = HashSet::new();
    let all = show.all();
    assert!(all.iter().all(|cue| ids.insert(cue.id)), "an id twice");
    assert_eq!(all.len(), show.roots().flat_map(|root| with_inner([root])).count());
    for cue in all {
        let mut triggers = HashSet::new();
        assert!(
            cue.triggers().all(|(_, trigger)| triggers.insert(trigger.id)),
            "a trigger id twice in a cue"
        );
        if let CueKind::Playlist(list) = &cue.kind {
            assert!(list.items.iter().flat_map(|item| &item.marks).all(|mark| !mark.is_jump()));
        }
    }
    for cue in with_inner(show.hosts()) {
        assert_ne!(cue.kind.targets(), Some(&TRIGGER), "nothing triggers it");
    }
    for cue in show.own_cues() {
        assert!(!cue.is_scene() && cue.own_cues().is_empty());
        assert_eq!((cue.follow, cue.repeat), (Follow::default(), Repeat::Off));
        assert!(!matches!(cue.kind.targets(), Some(Targets::Previous(_))));
        for cue in with_inner([cue]) {
            assert!(cue.number.is_empty() && cue.hotkey.is_none() && cue.midi_trigger.is_none());
            assert!(cue.link.is_none() && !show.is_in_list(cue.id));
        }
    }
    // The file holds it as it is, and nothing is left to be done.
    let read = Show::from_file_json("x".as_ref(), &String::from_utf8(show_file_json(show)).unwrap()).unwrap();
    assert_eq!(&read, show);
    assert!(show.clone().sync_links(None).is_empty(), "linked cues differ");
}

#[test]
fn an_own_cue_is_in_the_file_and_keeps_only_what_it_can_have() {
    let listed = sound("listed");
    let mut nested = with_marks(sound("nested"), vec![links(1.0, listed.id), owns(2.0, sound("deep"))]);
    (nested.number, nested.link) = ("3".into(), Some(crate::LinkId::new()));
    let mut own = group(vec![nested]);
    own.number = "7".into();
    own.follow = Follow::new(FollowWhen::End);
    own.repeat = Repeat::Forever;
    own.hotkey = Some(Chord::new("KeyB", "B"));
    own.midi_trigger = Some(MidiTrigger::Note { channel: 0, note: 1 });
    let previous = Cue::new(CueKind::control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous)));
    let marks = vec![owns(1.0, own), owns(2.0, Cue::new(CueKind::Scene(SceneCue {}))), owns(3.0, previous)];
    let mut e = Editor::new(show(vec![listed, sound("music")]));
    let music = Cue { id: e.show().cues[1].id, ..with_marks(sound("music"), marks) };
    assert!(e.update(music));
    check(e.show());

    let music = &e.show().cues[1];
    let [(_, first), (_, scene), (_, third)] = music.triggers().collect::<Vec<_>>()[..] else { panic!() };
    assert_eq!(scene.starts, None);
    assert_eq!(third.own_cue().unwrap().kind.targets(), Some(&TRIGGER));
    let CueKind::Group(inside) = &first.own_cue().unwrap().kind else { panic!("the group") };
    let nested: Vec<_> = inside.cues[0].triggers().map(|(_, trigger)| trigger.starts.clone()).collect();
    assert_eq!(nested, [Some(CueStart::Link(e.show().cues[0].id)), None], "links only");

    let file: serde_json::Value = serde_json::from_slice(&show_file_json(e.show())).unwrap();
    let written = &file["cues"][1]["marks"][2]["trigger"]["starts"]["cue"];
    assert_eq!((&written["type"], &written["targets"]), (&json!("pan"), &json!("trigger")));
    assert!(written.get("follow").is_none(), "defaults are left out as in every cue");
}

#[test]
fn own_cues_are_found_like_all_others() {
    let inner = sound("inner");
    let (own, other) = (group(vec![inner.clone()]), sound("other"));
    let on_board = with_marks(sound("board"), vec![owns(1.0, other.clone())]);
    let mut page = BoardPage::new("P".into());
    page.buttons.push(BoardButton::own(Cell::new(0, 0), on_board.clone()));
    let music = with_marks(sound("music"), vec![owns(4.0, own.clone())]);
    let mut show = Show { soundboard: vec![page], ..show(vec![group(vec![music.clone()])]) };
    check(&show);

    let titles: Vec<_> = show.all().into_iter().map(|cue| cue.title.clone()).collect();
    assert_eq!(titles, ["", "music", "board", "", "inner", "other"]);
    let files: Vec<_> = show.roots().flat_map(Cue::media_files).collect();
    assert_eq!(files, ["music.wav", "board.wav", "inner.wav", "other.wav"]);
    for id in [own.id, other.id] {
        assert!(show.is_root(id) && !show.takes_keys(id) && !show.is_in_list(id));
        assert_eq!((show.index_of(id), show.place_of(id), show.next_after(id)), (None, None, None));
        assert!(show.button_of(id).is_none());
        assert_eq!(show.cue_mut(id).map(|cue| cue.id), Some(id));
    }
    assert_eq!(show.groups_around(inner.id), [own.id]);
    assert_eq!(show.place_of(inner.id), Some((Some(own.id), 0)));
    let place = show.own_place(inner.id).unwrap();
    assert_eq!((place.of.id, place.at), (music.id, MarkPlace { item: None, at: 4.0 }));
    assert!(show.own_place(music.id).is_none());
    assert!(!music.holds(own.id) && music.descendants().is_empty(), "beside it, not in it");
}

#[test]
fn copies_have_own_cues_of_their_own() {
    let other = sound("other");
    let mut stop = fade(vec![other.id]);
    let mut e = Editor::new(show(vec![sound("music")]));
    let id = e.show().cues[0].id;
    stop.title = "stop".into();
    let mut lower = fade(vec![id]);
    lower.title = "lower".into();
    let marks = vec![owns(1.0, other), owns(2.0, group(vec![stop, lower]))];
    e.update(Cue { id, ..with_marks(sound("music"), marks) });
    for linked in [false, true] {
        let copy = e.duplicate(id, linked).unwrap();
        check(e.show());
        let (before, after) = (e.show().cue(id).unwrap(), e.show().cue(copy).unwrap());
        assert!(own_ids(before).iter().all(|id| !own_ids(after).contains(id)));
        let inside = with_inner(after.own_cues());
        assert_eq!(targets(inside[2]), [inside[0].id], "its own of the other trigger");
        assert_eq!(targets(inside[3]), [copy], "itself");
    }

    // The list's copies and a page's.
    let music = e.show().cues[0].clone();
    let copies = Cue::copies([&music], true);
    assert!(own_ids(&copies[0]).iter().all(|id| e.show().cue(*id).is_none()));
    let mut page = BoardPage::new("P".into());
    page.buttons = BoardButton::copies([&music]);
    let again = page.duplicate();
    e.change(|show| show.soundboard = vec![page, again]);
    check(e.show());
}

#[test]
fn a_part_copied_with_triggers_copies_their_cues() {
    let other = sound("other");
    let marks = vec![owns(1.0, other.clone()), owns(1.5, fade(vec![other.id]))];
    let music = with_marks(sound("music"), marks);
    let CueKind::Sound(mut parts) = music.kind.clone() else { panic!() };
    parts.split_part_at(2.0, 10.0);
    parts.duplicate_part(0, 10.0);
    let own: Vec<_> = parts.triggers().map(|(at, trigger)| (at, trigger.own_cue().unwrap())).collect();
    assert_eq!(own.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [1.0, 1.5, 3.0, 3.5]);
    assert_eq!((own[0].1.id, targets(own[1].1)), (other.id, &[other.id][..]), "the ones there stay");
    assert_eq!(targets(own[3].1), [own[2].1.id], "copied together");
    check(&show(vec![Cue { kind: CueKind::Sound(parts), ..music }]));
}

#[test]
fn linked_cues_share_own_cues_but_for_their_ids() {
    let mut e = Editor::new(show(vec![sound("music"), sound("other")]));
    let id = e.show().cues[0].id;
    let inner = vec![sound("a"), fade(vec![id])];
    e.update(Cue { id, ..with_marks(sound("music"), vec![owns(1.0, group(inner))]) });
    let copy = e.duplicate(id, true).unwrap();
    let ids = |e: &Editor| (own_ids(e.show().cue(id).unwrap()), own_ids(e.show().cue(copy).unwrap()));
    let before = ids(&e);

    // Changed in the one, with a new cue before the others.
    let own = before.1[0];
    let mut changed = e.show().cue(own).unwrap().clone();
    changed.title = "Both".into();
    let CueKind::Group(group) = &mut changed.kind else { panic!() };
    group.cues.insert(0, sound("new"));
    assert!(e.update(changed));
    check(e.show());
    let after = ids(&e);
    for (before, after) in [(&before.0, &after.0), (&before.1, &after.1)] {
        assert_eq!((after[0], &after[2..]), (before[0], &before[1..]), "each cue keeps its id");
    }
    assert_eq!(e.show().cue(before.0[0]).unwrap().title, "Both");
    let aimed = |of: usize| targets(e.show().cue([&after.0, &after.1][of][3]).unwrap())[0];
    assert_eq!((aimed(0), aimed(1)), (id, copy));

    // An instance can aim at the other one too.
    let mut crossed = e.show().cue(after.1[3]).unwrap().clone();
    *crossed.kind.targets_mut().unwrap() = Targets::Cues(vec![id]);
    e.update(crossed);
    check(e.show());
    let now = ids(&e);
    assert_eq!(targets(e.show().cue(now.0[3]).unwrap()), [copy]);
    assert_eq!(targets(e.show().cue(now.1[3]).unwrap()), [id]);

    // No link of an own cue itself.
    let other = e.show().cues.last().unwrap().id;
    assert_eq!(e.link(other, &[now.0[1]]), Err(ShowError::OwnCueStays));
}

#[test]
fn an_own_cue_goes_with_its_trigger_and_comes_back() {
    let own = sound("own");
    let marks = vec![owns(1.0, own.clone()), Mark::jump(2.0)];
    let music = with_marks(sound("music"), marks);
    let mut e = Editor::new(show(vec![music.clone(), fade(vec![own.id, music.id])]));
    let gone = |e: &Editor| {
        assert!(e.show().cue(own.id).is_none());
        check(e.show());
    };
    let back = |e: &mut Editor| {
        assert!(e.undo());
        assert_eq!(e.show().cue(own.id), Some(&own));
        assert_eq!(targets(&e.show().cues[1]), [own.id, music.id]);
    };
    // Made a jump mark, removed, deleted by itself, deleted with its cue.
    e.update(with_marks(music.clone(), vec![Mark::jump(1.0), Mark::jump(2.0)]));
    gone(&e);
    assert_eq!(targets(&e.show().cues[1]), [music.id], "nothing aims at what is gone");
    back(&mut e);
    e.update(with_marks(music.clone(), vec![Mark::jump(2.0)]));
    gone(&e);
    back(&mut e);
    e.delete(&[own.id]);
    gone(&e);
    assert_eq!(e.show().cues[0].triggers().count(), 1, "the trigger is still to be given one");
    back(&mut e);
    e.delete(&[music.id]);
    gone(&e);
    back(&mut e);
}

#[test]
fn an_own_cue_stays_where_it_is() {
    let (inner, second) = (sound("inner"), sound("second"));
    let nested = group(vec![second.clone()]);
    let own = group(vec![inner.clone(), nested.clone()]);
    let music = with_marks(sound("music"), vec![owns(1.0, own.clone())]);
    let mut e = Editor::new(show(vec![music.clone(), group(Vec::new()), sound("last")]));
    let (listed, last) = (e.show().cues[1].id, e.show().cues[2].id);
    let before = e.show().clone();
    assert_eq!(e.move_into(&[own.id], None, 0), Ok(false));
    assert_eq!(e.move_into(&[inner.id], None, 0), Err(ShowError::OwnCueStays));
    assert_eq!(e.move_into(&[inner.id], Some(listed), 0), Err(ShowError::OwnCueStays));
    assert_eq!(e.move_into(&[last], Some(own.id), 0), Err(ShowError::OwnCueStays));
    assert!(!e.move_to(&[own.id], 1));
    assert_eq!(e.duplicate(own.id, false), None);
    assert_eq!(e.group(&[own.id]), Err(ShowError::GroupMainOnly));
    assert_eq!((e.show(), e.can_undo()), (&before, false));
    // In its own group cues are moved, grouped and copied as in any.
    assert_eq!(e.move_into(&[second.id], Some(own.id), 0), Ok(true));
    let made = e.group(&[second.id, inner.id]).unwrap();
    assert_eq!(e.show().groups_around(inner.id), [own.id, made]);
    assert!(e.duplicate(inner.id, false).is_some());
    check(e.show());
}

#[test]
fn ids_taken_from_elsewhere_are_changed_where_they_came_to() {
    let own = sound("own");
    let owner = with_marks(sound("owner"), vec![owns(1.0, own.clone())]);
    let listed = sound("listed");
    let mut e = Editor::new(show(vec![sound("music"), owner.clone(), listed.clone()]));
    let id = e.show().cues[0].id;
    // Triggers copied from the other cue as they are, and one that has the id of a cue of the list.
    let marks = vec![owns(1.0, own.clone()), owns(2.0, own.clone()), owns(3.0, listed.clone())];
    e.update(Cue { id, ..with_marks(sound("music"), marks) });
    check(e.show());
    assert_eq!(own_ids(&e.show().cues[1]), [own.id]);
    assert_eq!(e.show().cues[2].id, listed.id);
    assert_eq!(e.show().cues[0].own_cues().len(), 3);
}

/// The triggers of a playlist's items, wherever these go.
#[test]
fn items_of_a_playlist_have_triggers_of_their_own() {
    let (listed, own) = (sound("listed"), sound("own"));
    let passes = |mut mark: Mark, passes: &[u32]| {
        mark.as_trigger_mut().unwrap().passes = Passes::only(passes.iter().copied());
        mark
    };
    let first = vec![Mark::jump(0.5), owns(1.0, own.clone()), passes(links(2.0, listed.id), &[2])];
    let music = playlist(vec![first, vec![owns(3.0, fade(vec![own.id]))]]);
    let id = music.id;
    let mut e = Editor::new(show(vec![listed.clone(), sound("other")]));
    e.insert(1, music);
    check(e.show());
    let list = |e: &Editor| e.show().cue(id).unwrap().clone();
    assert_eq!(items_of(&list(&e))[0].marks.len(), 2, "nothing to jump to");
    let place = e.show().own_place(own.id).unwrap();
    assert_eq!((place.of.id, place.at), (id, MarkPlace { item: Some(0), at: 1.0 }));

    // What fires on which pass: all of it if the playlist does not repeat.
    let CueKind::Playlist(mut playing) = list(&e).kind else { panic!() };
    let on = |list: &PlaylistCue, pass| -> Vec<(f64, bool)> {
        let item = list.item_on_pass(0, pass).unwrap();
        item.triggers().map(|(at, trigger)| (at, trigger.passes == Passes::Every)).collect()
    };
    assert_eq!((on(&playing, 1), on(&playing, 2)), (vec![(1.0, true)], vec![(1.0, true), (2.0, true)]));
    assert_eq!(CueKind::Playlist(playing.clone()).repeat_at(place.at, 9.0), Repeat::Forever);
    playing.looping = false;
    assert_eq!(on(&playing, 1), [(1.0, true), (2.0, true)]);
    assert_eq!(CueKind::Playlist(playing).repeat_at(place.at, 9.0), Repeat::Off);

    // Turned round, the items take their triggers along.
    let mut turned = list(&e);
    let ids: Vec<TriggerId> = turned.triggers().map(|(_, trigger)| trigger.id).collect();
    items_mut(&mut turned).reverse();
    e.update(turned);
    let after: Vec<TriggerId> = list(&e).triggers().map(|(_, trigger)| trigger.id).collect();
    assert_eq!(after, [ids[2], ids[0], ids[1]]);
    assert_eq!(e.show().own_place(own.id).unwrap().at.item, Some(1));

    // An item twice in the list, and in another one: the copy gets its own.
    let mut twice = list(&e);
    let copied = items_of(&twice)[1].clone();
    items_mut(&mut twice).push(copied.clone());
    e.update(twice);
    check(e.show());
    assert_eq!(list(&e).triggers().map(|(_, own)| own.id).collect::<Vec<_>>()[..3], after);
    assert_eq!(e.show().own_place(own.id).unwrap().at.item, Some(1), "the one there stays");
    e.insert(0, playlist(vec![copied.marks]));
    check(e.show());
    assert_eq!(e.show().own_place(own.id).unwrap().of.id, id);

    // Linked and copied playlists, and one gone.
    for linked in [false, true] {
        let copy = e.duplicate(id, linked).unwrap();
        check(e.show());
        assert!(own_ids(&list(&e)).iter().all(|id| !own_ids(e.show().cue(copy).unwrap()).contains(id)));
        let mut fewer = list(&e);
        items_mut(&mut fewer).remove(0);
        e.update(fewer);
        check(e.show());
        assert_eq!(items_of(e.show().cue(copy).unwrap()).len(), if linked { 2 - 1 } else { 3 });
    }
    let mut limited = list(&e);
    let loud = own_ids(&limited)[0];
    limited.visit_mut(&mut |cue| {
        if let CueKind::Sound(sound) = &mut cue.kind {
            sound.volume_db = 60.0;
        }
    });
    limited.cap_changed_levels(e.show().cue(id), e.show().level_limits);
    assert!(limited.levels().iter().any(|(id, db)| *id == loud && *db < 60.0), "own cues keep to the limits");
    e.delete(&[loud]);
    check(e.show());
    assert!(list(&e).triggers().any(|(_, trigger)| trigger.starts.is_none()));
}

/// Every edit in any order, on cues of all places.
#[test]
fn no_two_cues_ever_have_the_same_id() {
    for seed in 0..40 {
        let mut dice = fastrand::Rng::with_seed(seed);
        let mut e = Editor::new(show((0..4).map(|i| sound(&i.to_string())).collect()));
        let mut history = vec![e.show().clone()];
        let mut clipboard: Vec<Cue> = Vec::new();
        for _ in 0..60 {
            let before = e.show().clone();
            let ids: Vec<CueId> = before.all().iter().map(|cue| cue.id).collect();
            let any = |dice: &mut fastrand::Rng| ids[dice.usize(..ids.len())];
            let (one, two) = (any(&mut dice), any(&mut dice));
            let revision = e.revision();
            edit(&mut e, &mut dice, (one, two), &mut clipboard);
            check(e.show());
            if e.show().cues.is_empty() {
                e.insert(0, sound("again"));
            }
            if e.revision() != revision {
                history.push(before);
            }
        }
        while e.undo() {
            check(e.show());
        }
        assert_eq!(Some(e.show()), history.first(), "{seed}");
    }
}

fn any_cue(dice: &mut fastrand::Rng, others: (CueId, CueId)) -> Cue {
    match dice.usize(..6) {
        0 => group(vec![
            sound("in"),
            fade(vec![others.0]),
            with_marks(sound("on"), vec![links(1.0, others.1)]),
        ]),
        1 => fade(vec![others.0, others.1]),
        2 => Cue::new(CueKind::GoTo(GoToCue { target: Some(others.0), start: true })),
        3 => with_marks(sound("deep"), vec![owns(1.0, sound("deeper"))]),
        4 => playlist(vec![vec![], vec![links(1.0, others.0), owns(2.0, sound("track's"))]]),
        _ => sound("some"),
    }
}

fn edit(e: &mut Editor, dice: &mut fastrand::Rng, (one, two): (CueId, CueId), clipboard: &mut Vec<Cue>) {
    let show = e.show().clone();
    let music: Vec<&Cue> =
        show.all().into_iter().filter(|cue| !cue.media_files().is_empty() && !cue.is_group()).collect();
    let music = if music.is_empty() { None } else { Some(music[dice.usize(..music.len())]) };
    let index = dice.usize(..=show.cues.len());
    match dice.usize(..23) {
        // The items of a playlist in another order, one twice, elsewhere or gone, and a sound made a playlist or back.
        20..=22 => {
            let Some(mut music) = music.cloned() else { return };
            let other = show.all().into_iter().rfind(|cue| matches!(cue.kind, CueKind::Playlist(_)));
            match &mut music.kind {
                CueKind::Playlist(list) => match dice.usize(..5) {
                    0 => list.items.reverse(),
                    1 if list.items.len() > 1 => drop(list.items.pop()),
                    2 => music.kind = CueKind::Sound(list.item(0).unwrap()),
                    3 => list.items.extend(other.map(|other| items_of(other)[0].clone())),
                    _ => list.items.push(list.items[0].clone()),
                },
                CueKind::Sound(sound) => music.kind = playlist(vec![sound.marks.clone(), vec![]]).kind,
                _ => return,
            }
            e.update(music);
        }
        0 => drop(e.insert(index, any_cue(dice, (one, two)))),
        // Another set of triggers, some with cues taken from elsewhere as they are.
        1..=5 => {
            let Some(music) = music else { return };
            let mut music = music.clone();
            let marks = match &mut music.kind {
                CueKind::Sound(sound) => &mut sound.marks,
                CueKind::Playlist(list) => {
                    let i = dice.usize(..list.items.len());
                    &mut list.items[i].marks
                }
                _ => return,
            };
            for _ in 0..=dice.usize(..3) {
                let at = f64::from(dice.u32(..90)) / 10.0;
                match dice.usize(..6) {
                    0 => marks.push(links(at, one)),
                    1 => marks.push(owns(at, show.cue(one).unwrap().clone())),
                    2 if !marks.is_empty() => {
                        let i = dice.usize(..marks.len());
                        marks[i] = Mark::jump(at);
                    }
                    3 if !marks.is_empty() => {
                        drop(marks.remove(dice.usize(..marks.len())));
                    }
                    _ => marks.push(owns(at, any_cue(dice, (one, two)))),
                }
            }
            e.update(music);
        }
        6 => {
            let Some(mut music) = music.cloned() else { return };
            let mut split = |sound: &mut SoundCue| {
                sound.split_part_at(f64::from(dice.u32(1..9)), 10.0);
                sound.duplicate_part(dice.usize(..2), 10.0);
            };
            match &mut music.kind {
                CueKind::Sound(sound) => split(sound),
                CueKind::Playlist(list) => {
                    let mut item = list.item(0).unwrap();
                    split(&mut item);
                    list.set_item_parts(0, &item);
                }
                _ => return,
            }
            e.update(music);
        }
        7 => drop(e.duplicate(one, false)),
        8 | 9 => drop(e.duplicate(one, true)),
        10 => drop(e.link(one, &[two])),
        11 => e.unlink(&[one]),
        12 => e.delete(&[one]),
        13 => {
            let group = show.all().into_iter().filter(|cue| cue.is_group()).map(|cue| cue.id).next_back();
            let _ = e.move_into(&[one, two], group.filter(|_| dice.bool()), index);
        }
        14 => drop(e.group(&[one])),
        15 => drop(e.ungroup(&[one])),
        16 => *clipboard = vec![show.cue(one).unwrap().clone(), show.cue(two).unwrap().clone()],
        17 => {
            let copies = Cue::copies(&*clipboard, true);
            e.change(|show| show.cues.splice(index..index, copies).for_each(drop));
        }
        18 => {
            let mut page = BoardPage::new("P".into());
            page.buttons = BoardButton::copies(&show.cues[..]);
            let cells: Vec<Cell> = page.cells().collect();
            for (button, cell) in page.buttons.iter_mut().zip(cells) {
                button.cell = cell;
            }
            page.buttons.truncate(4);
            let again = page.duplicate();
            e.change(|show| show.soundboard = vec![page, again]);
        }
        _ => {
            if dice.bool() {
                e.undo()
            } else {
                e.redo()
            };
        }
    }
}

#[test]
fn preset_updates_keep_the_ids_of_own_cues() {
    let id = TriggerId::new();
    let marks = |id: TriggerId, own: Vec<Cue>| {
        let mark = |(i, cue): (usize, Cue)| {
            let mut mark = owns(i as f64, cue);
            mark.as_trigger_mut().unwrap().id = if i == 0 { id } else { TriggerId::new() };
            mark
        };
        own.into_iter().enumerate().map(mark).collect::<Vec<_>>()
    };
    let (first, second) = (sound("first"), sound("second"));
    let old = marks(id, vec![first.clone(), fade(vec![first.id]), second.clone()]);
    let anew = sound("first");
    let mut new = marks(id, vec![anew.clone(), fade(vec![anew.id])]);
    crate::keep_triggers(&mut new, &old);
    let own: Vec<&Cue> = new.iter().filter_map(|mark| mark.as_trigger()?.own_cue()).collect();
    let before: Vec<CueId> = old.iter().filter_map(|mark| Some(mark.as_trigger()?.own_cue()?.id)).collect();
    assert_eq!((own[0].id, own[1].id), (before[0], before[1]));
    assert_eq!(targets(own[1]), [first.id]);
}

/// Also in a group, it acts on the very cue whose trigger it is: a copy's on the copy, a linked cue's on that one.
#[test]
fn an_own_cue_can_act_on_the_cue_with_its_trigger() {
    let acting = || Cue::new(CueKind::control(ControlKind::Effect, TRIGGER));
    let (alone, inside) = (acting(), acting());
    let ids = [alone.id, inside.id];
    let music =
        with_marks(sound("music"), vec![owns(1.0, alone), owns(2.0, group(vec![sound("hit"), inside]))]);
    let list = playlist(vec![vec![], vec![owns(1.0, acting())]]);
    let (id, in_list) = (music.id, list.own_cues()[0].id);
    let mut e = Editor::new(show(vec![group(vec![music.clone()]), list.clone()]));
    let acts_on = |show: &Show, cue: CueId| show.chosen_targets(cue, &TRIGGER);
    assert_eq!(ids.map(|cue| acts_on(e.show(), cue)), [[id], [id]]);
    assert_eq!(acts_on(e.show(), in_list), [list.id]);
    assert_eq!(acts_on(e.show(), id), []);

    let copy = music.copy();
    e.insert(2, copy.clone());
    check(e.show());
    for own in with_inner(copy.own_cues()).into_iter().filter(|cue| cue.kind.targets().is_some()) {
        assert_eq!(own.kind.targets(), Some(&TRIGGER));
        assert_eq!(acts_on(e.show(), own.id), [copy.id]);
    }

    let modes = |cue: CueId| e.show().target_modes(e.show().cue(cue).unwrap());
    assert_eq!(modes(ids[0])[..2], [TargetMode::Trigger, TargetMode::Cues], "none before it");
    assert_eq!(modes(ids[1])[..2], [TargetMode::Trigger, TargetMode::Previous]);
}

/// A cue that no trigger has of its own has none to act on, in a group neither.
#[test]
fn outside_of_a_trigger_the_target_is_to_be_chosen() {
    let acting = |kind| Cue::new(CueKind::control(kind, TRIGGER));
    let listed = acting(ControlKind::Volume);
    let id = listed.id;
    let mut e = Editor::new(show(vec![sound("music")]));
    e.insert(1, listed);
    e.insert(2, group(vec![acting(ControlKind::Pan)]));
    check(e.show());
    assert_eq!(e.show().cue(id).unwrap().kind.targets(), Some(&Targets::Cues(vec![])));
    assert!(!e.show().target_modes(e.show().cue(id).unwrap()).contains(&TargetMode::Trigger));
}
