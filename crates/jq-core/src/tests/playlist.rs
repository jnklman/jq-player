//! Playlists: their items in turn, shuffled, skipped, with settings of their own.

use super::*;

#[test]
fn playlist_plays_its_items_in_turn_then_follows() {
    let mut rig = Rig::new(vec![
        with_follow(playlist("1", &["len200.wav", "len300.wav"], 0.0, false), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(250);
    assert_eq!(item(&rig), Some((1, 2)), "second item started without a gap");
    assert_eq!(rig.active(), ["1"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "the next cue follows the last item");
}

#[test]
fn playlist_gap_and_repeat() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.1, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(150);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::StartCue(id));
    rig.run(10);
    // Swallowed silently (second trigger "ignore").
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(200);
    assert_eq!(item(&rig), Some((0, 2)), "starts over");
}

#[test]
fn playlist_gap_is_reported_with_the_next_item() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.2, true);
    let mut rig = Rig::new(vec![list]);
    let gap = |rig: &Rig| {
        let state = rig.runner.state(rig.now());
        state.gaps.first().map(|g| (g.next.index, g.next.count, g.remaining, g.paused))
    };
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(gap(&rig), None, "playing, not in a gap");
    rig.run(100);
    let (index, count, remaining, paused) = gap(&rig).expect("in the gap");
    assert_eq!((index, count, paused), (1, 2, false));
    assert!(remaining > 0.1 && remaining <= 0.2, "{remaining}");
    rig.act(Action::PauseAll);
    rig.run(500);
    let (_, _, held, paused) = gap(&rig).expect("still in the gap");
    assert!(paused && (held - remaining).abs() < 0.02, "{held} vs {remaining}");
    rig.act(Action::ResumeAll);
    rig.run(250);
    assert_eq!(gap(&rig), None);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(150);
    assert_eq!(gap(&rig).map(|g| g.0), Some(0), "repeating: the first item is next");
}

#[test]
fn stopping_a_playlist_also_ends_its_gap() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.2, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list.clone()]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::StopCue(id));
    rig.run(500);
    assert!(rig.active().is_empty());

    let mut rig = Rig::new(vec![list, stop_cue("2", Targets::All(AllKeyword::All))]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    rig.run(500);
    assert!(rig.active().is_empty(), "a stop cue ends the gap too");
}

fn has_next(rig: &Rig) -> bool {
    rig.runner.state(rig.now()).active.first().is_some_and(|a| a.has_next)
}

#[test]
fn next_item_fades_out_then_waits_the_gap() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.1, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.1;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(has_next(&rig));
    rig.act(Action::NextItem(id));
    rig.run(50);
    assert_eq!(item(&rig), Some((0, 2)), "fading out");
    assert!(!has_next(&rig), "already on its way");
    rig.run(100);
    assert!(rig.active().is_empty(), "in the gap");
    assert_eq!(rig.runner.state(rig.now()).gaps.len(), 1);
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!(level_db(&rig) > -1.0, "the next item plays at its own level");
    assert!(!has_next(&rig), "the last item");
    rig.act(Action::NextItem(id));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "nothing after the last item");
}

#[test]
fn second_trigger_next_item_skips_to_the_next_item() {
    let list = with_second(
        playlist("1", &["len2000.wav", "len2000.wav", "len2000.wav"], 0.5, false),
        SecondTrigger::NextItem,
    );
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::StartCue(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((1, 3)), "a trigger in the gap starts the next item at once");
}

#[test]
fn next_item_without_fade_out_or_gap_goes_on_at_once() {
    let list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!(has_next(&rig), "repeating: the first item follows the last");
    rig.act(Action::NextItem(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((0, 2)), "starts over");
}

#[test]
fn next_item_in_the_gap_starts_it_at_once() {
    let list = playlist("1", &["len100.wav", "len2000.wav", "len2000.wav"], 1.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(200);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::NextItem(id));
    rig.run(20);
    assert_eq!(item(&rig), Some((1, 3)));
    assert!(rig.runner.state(rig.now()).gaps.is_empty());

    // Paused in the gap: the item starts paused.
    rig.act(Action::NextItem(id));
    rig.run(500);
    assert!(rig.active().is_empty(), "in the second gap");
    rig.act(Action::PauseCue(id));
    rig.act(Action::NextItem(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!(a.item.map(|i| i.index), Some(2));
    assert!(a.paused && a.elapsed == 0.0, "{a:?}");
}

#[test]
fn next_item_while_paused_goes_on_at_once_and_stays_paused_at_its_start() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.5, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.3;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(300);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    assert!(has_next(&rig), "a paused item can go on too");
    rig.act(Action::NextItem(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!(a.item.map(|i| i.index), Some(1), "no fade, no gap");
    assert!(a.paused && a.elapsed == 0.0 && a.progress == 0.0, "{a:?}");
    assert_eq!(rig.active(), ["1"], "the paused item is gone");
    rig.act(Action::ResumeCue(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert!(!a.paused && (a.elapsed - 0.2).abs() < 0.03, "plays from its start: {a:?}");
}

#[test]
fn next_item_while_paused_during_its_fade_skips_the_rest() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.5, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.5;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(100);
    rig.act(Action::PauseCue(id));
    assert!(has_next(&rig));
    rig.act(Action::NextItem(id));
    rig.run(50);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!((a.item.map(|i| i.index), a.paused), (Some(1), true));
}

#[test]
fn fading_a_playlist_on_its_way_to_the_next_item_ends_it() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.2;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.2, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(50);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    let notices = rig.runner.take_notices();
    assert!(notices.is_empty(), "no warning, the fade ends it: {notices:?}");
    rig.run(400);
    assert!(rig.active().is_empty());
    assert!(rig.runner.state(rig.now()).gaps.is_empty());
}

#[test]
fn next_item_keeps_a_faded_level() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let mut down = fade("2", Targets::Cues(vec![list.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(100);
    assert!((level_db(&rig) + 20.0).abs() < 0.5, "{}", level_db(&rig));
}

#[test]
fn playlist_items_play_with_their_own_normalization() {
    let mut list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        (p.items[0].normalize_db, p.items[1].normalize_db) = (Some(-3.0), Some(-9.0));
    }
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    rig.run(250);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn normalizing_a_running_playlist_changes_the_item_playing() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Playlist(p)) = show.cue_mut(id).map(|c| &mut c.kind) {
        // Only the offset of the item playing counts.
        (p.items[0].normalize_db, p.items[1].normalize_db) = (Some(-3.0), Some(-9.0));
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn broken_playlist_item_is_skipped() {
    let mut rig = Rig::new(vec![playlist("1", &["missing.wav", "len300.wav"], 0.0, false)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(item(&rig), Some((1, 2)));
    let notices = rig.runner.take_notices();
    assert!(notices.iter().any(|n| matches!(n, Notice::CueFailed { item: Some(1), .. })), "{notices:?}");
}

#[test]
fn a_broken_last_playlist_item_keeps_the_chain() {
    // Without a gap (at once) and with one (by its timer).
    for gap in [0.0, 0.05] {
        let mut rig = Rig::new(vec![
            with_follow(playlist("1", &["len100.wav", "missing.wav"], gap, false), FollowWhen::End),
            sound("2", "len500.wav"),
        ]);
        rig.act(Action::Go);
        rig.run(200);
        assert_eq!(rig.active(), ["2"], "gap {gap}");
        let notices = rig.runner.take_notices();
        assert!(notices.iter().any(|n| matches!(n, Notice::CueFailed { item: Some(2), .. })), "{notices:?}");
    }
}

/// The files the playlist plays (list index), one entry per item, for `ms`.
fn played_files(rig: &mut Rig, ms: u64) -> Vec<usize> {
    let mut files = Vec::new();
    let mut last = None;
    for _ in 0..ms / 10 {
        rig.run(10);
        let now = rig.runner.state(rig.now()).active.first().and_then(|a| a.item).map(|i| (i.index, i.file));
        if now.is_some() && now != last {
            files.extend(now.map(|(_, file)| file));
        }
        last = now;
    }
    files
}

#[test]
fn shuffled_playlist_keeps_its_order_for_all_passes_until_started_again() {
    let list = shuffled(Shuffle::PerStart, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.seed_shuffle(1);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 3 * 6 * 80);
    assert!(files.len() >= 18, "{files:?}");
    let pass = files[..6].to_vec();
    assert_eq!(sorted(pass.clone()), [0, 1, 2, 3, 4, 5], "every item once a pass");
    assert_ne!(pass, [0, 1, 2, 3, 4, 5], "shuffled");
    assert_eq!(files[6..12], pass);
    assert_eq!(files[12..18], pass);

    rig.act(Action::StopCue(id));
    rig.run(50);
    rig.act(Action::StartCue(id));
    let again = played_files(&mut rig, 6 * 80);
    assert_eq!(sorted(again[..6].to_vec()), [0, 1, 2, 3, 4, 5]);
    assert_ne!(again[..6], pass, "a new start draws a new order");
}

#[test]
fn shuffled_playlist_reshuffles_every_pass() {
    let mut rig = Rig::new(vec![shuffled(Shuffle::PerPass, true)]);
    rig.runner.seed_shuffle(2);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 4 * 6 * 80);
    assert!(files.len() >= 24, "{files:?}");
    let passes: Vec<Vec<usize>> = files[..24].chunks(6).map(<[usize]>::to_vec).collect();
    for pass in &passes {
        assert_eq!(sorted(pass.clone()), [0, 1, 2, 3, 4, 5]);
    }
    assert!(passes.windows(2).any(|pair| pair[0] != pair[1]), "{passes:?}");
    assert!(files.windows(2).all(|pair| pair[0] != pair[1]), "no item twice in a row: {files:?}");
}

#[test]
fn shuffled_playlist_without_repeat_ends_after_one_pass() {
    let mut rig = Rig::new(vec![
        with_follow(shuffled(Shuffle::PerPass, false), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.runner.seed_shuffle(3);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 6 * 80);
    assert_eq!(sorted(files), [0, 1, 2, 3, 4, 5]);
    rig.run(50);
    assert_eq!(rig.active(), ["2"], "the next cue follows the last item");
}

#[test]
fn shuffled_playlist_arms_the_item_it_starts_with() {
    let mut list = playlist("1", &["len1000.wav", "len1001.wav", "len1002.wav", "len1003.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.shuffle = Shuffle::PerStart;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.seed_shuffle(4);
    rig.wait_armed(id);
    let loaded = rig.loader.loads.lock().unwrap().clone();
    rig.runner.take_notices();
    rig.act(Action::Go);
    rig.run(20);
    let item = rig.runner.state(rig.now()).active.first().and_then(|a| a.item).expect("plays");
    assert_eq!(item.index, 0);
    let file = format!("len{}.wav", 1000 + item.file);
    assert!(loaded.iter().any(|p| p.ends_with(&file)), "{file} armed: {loaded:?}");
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| !matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
}

#[test]
fn pause_holds_a_wait_in_a_sequence_and_a_playlist_gap() {
    let mut rig = Rig::new(vec![
        group_of(
            "G",
            GroupMode::Sequence,
            vec![with_follow(wait("w", 0.2), FollowWhen::End), sound("a", "len500.wav")],
        ),
        playlist("P", &["len100.wav", "len100.wav"], 0.1, false),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(rig.active(), [] as [&str; 0], "wait running, playlist in its gap");
    rig.act(Action::PauseAll);
    assert!(rig.runner.state(rig.now()).fading[0].paused);
    rig.run(1000);
    assert!(rig.active().is_empty());
    rig.act(Action::ResumeAll);
    rig.run(30);
    assert!(rig.active().is_empty());
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["P", "a"]);
}

#[test]
fn a_fade_to_the_next_item_ends_only_the_item_unless_the_playlist_is_faded() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.4;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.4, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::NextItem, 0.3), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::FadeCue(id));
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
}

#[test]
fn a_kept_playlist_goes_on_with_its_items() {
    let mut list = playlist("1", &["len1000.wav", "len1000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        (p.fade_out, p.shuffle) = (0.4, Shuffle::PerStart);
    }
    let id = list.id;
    let keep: [fn(&mut Rig, CueId); 2] =
        [|rig, id| rig.act(Action::FadeCue(id)), |rig, _| rig.act(Action::FadeAll)];
    for fade_out in keep {
        let mut rig = Rig::new(vec![list.clone()]);
        rig.act(Action::Go);
        rig.run(100);
        let first = active_state(&rig, "1").unwrap().item.unwrap();
        fade_out(&mut rig, id);
        rig.run(100);
        rig.act(Action::KeepCue(id));
        assert!(has_next(&rig));
        rig.run(1000);
        let second = active_state(&rig, "1").unwrap().item.unwrap();
        assert_eq!((second.index, second.file), (1, 1 - first.file), "in the order drawn");
    }
}

#[test]
fn every_point_works_with_a_playlist_a_group_and_a_wait_cue() {
    let points = [FollowWhen::Start, FollowWhen::After { secs: 0.1 }, FollowWhen::End];
    // Playlist and group both last 400 ms, the wait 400 ms.
    let cues = || {
        [
            playlist("1", &["len200.wav", "len200.wav"], 0.0, false),
            group_of("1", GroupMode::All, vec![sound("1a", "len400.wav")]),
            wait("1", 0.4),
        ]
    };
    for (point, at_ms) in points.into_iter().zip([0, 100, 400]) {
        for first in cues() {
            let mut rig = Rig::new(vec![with_follow(first, point), sound("2", "len1000.wav")]);
            let next = id_of(&rig, "2");
            rig.act(Action::Go);
            let started = |rig: &Rig| rig.runner.state(rig.now()).active.iter().any(|a| a.cue == next);
            if at_ms > 0 {
                rig.run(at_ms - 20);
                assert!(!started(&rig), "{point:?}");
            }
            rig.run(40);
            assert!(started(&rig), "{point:?}");
        }
    }
}

#[test]
fn a_playlist_starts_before_the_end_of_its_last_item_only() {
    let mut rig = Rig::new(vec![
        with_follow(
            playlist("1", &["len300.wav", "len300.wav"], 0.0, false),
            FollowWhen::BeforeEnd { secs: 0.1 },
        ),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(480);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn an_empty_playlist_goes_on_to_its_follow_cue() {
    let mut rig = Rig::new(vec![
        with_follow(playlist("1", &[], 0.0, false), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"], "{:?}", rig.runner.take_notices());
}

#[test]
fn a_playlist_arms_the_item_after_a_missing_one() {
    let list = playlist("1", &["len1000.wav", "missing.wav", "len300.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    // Time for the background loader to fail on the missing file and load the next.
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    rig.runner.take_notices();
    rig.run(600);
    assert_eq!(item(&rig), Some((2, 3)));
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| !matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
}

/// So does a playlist in the gap between two of its items.
#[test]
fn a_playlist_in_a_gap_is_reached_by_each_of_its_busses() {
    for (bus, ends) in [("main", true), ("foyer", true), ("side", false)] {
        let mut list = playlist("1", &["len100.wav", "len2000.wav"], 0.3, false);
        *list.kind.busses_mut().unwrap() = vec![BusSend::new("main"), BusSend::new("foyer")];
        let mut rig = Rig::new(vec![list, stop_cue("2", Targets::Bus { bus: bus.into() })]);
        rig.add_busses(&["foyer", "side"]);
        rig.act(Action::Go);
        rig.run(200);
        assert!(rig.active().is_empty(), "in the gap");
        rig.act(Action::Go);
        rig.run(300);
        assert_eq!(rig.active().is_empty(), ends, "{bus}");
    }
}

/// Like a stop, a pause of a bus reaches a playlist in a gap, but not one whose pre-wait still runs.
#[test]
fn a_bus_is_paused_with_playlists_in_a_gap_but_not_with_those_still_to_start() {
    for (pre_wait, pauses) in [(0.0, true), (0.5, false)] {
        let mut list = playlist("1", &["len100.wav", "len2000.wav"], 0.3, false);
        list.pre_wait = pre_wait;
        let mut rig =
            Rig::new(vec![list, pause_cue("2", Targets::Bus { bus: "main".into() }, PauseAction::Pause)]);
        rig.act(Action::Go);
        rig.run(200);
        assert!(rig.active().is_empty(), "in the gap or the pre-wait");
        rig.act(Action::Go);
        assert_eq!(rig.runner.state(rig.now()).any_paused, pauses);
        rig.run(350);
        assert_eq!(rig.active().is_empty(), pauses);
    }
}

#[test]
fn a_set_pan_stays_through_live_edits_and_the_next_playlist_item() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let id = list.id;
    let mut rig =
        Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.0), sound("3", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((1, 2)));
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the second item keeps the pan");
    edit_sound(&mut rig, "3", |s| s.volume_db = -6.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "a live edit elsewhere leaves it");
}

#[test]
fn a_playlist_pans_every_item_and_follows_live_edits() {
    let mut list = playlist("1", &["len200.wav", "len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.pan = -1.0;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), 1.0, 0.0)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the first item starts at the playlist's pan");
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert_eq!(frame(&mut rig), [0.5, 0.0], "and the second");
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(item(&rig), Some((2, 3)));
    assert_eq!(frame(&mut rig), [0.0, 0.5], "the third keeps the pan cue's pan");
    edit_playlist(&mut rig, "1", |p| p.volume_db = -0.0);
    edit_playlist(&mut rig, "1", |p| p.fade_out = 1.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.0, 0.5], "an edit of something else leaves it");
    edit_playlist(&mut rig, "1", |p| p.pan = 0.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.5], "an edited pan moves the running item");
}

#[test]
fn the_next_playlist_item_starts_at_the_rate_set() {
    let list = playlist("1", &["len500.wav", "len500.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list, rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 0.0)]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(700);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.item.map(|i| i.index), Some(1));
    assert!((a.rate - 80.0).abs() < 0.01, "{}", a.rate);
}

fn edit_playlist(rig: &mut Rig, number: &str, f: impl FnOnce(&mut PlaylistCue)) {
    let mut cue = rig.runner.show().cues.iter().find(|c| c.number == number).unwrap().clone();
    let CueKind::Playlist(p) = &mut cue.kind else { panic!("not a playlist cue") };
    f(p);
    assert!(rig.runner.live_edit(cue));
}

#[test]
fn live_edits_of_volume_and_rate_apply_to_a_running_playlist() {
    let mut rig = Rig::new(vec![playlist("1", &["len5000.wav"], 0.0, false)]);
    rig.act(Action::Go);
    rig.run(50);
    edit_playlist(&mut rig, "1", |p| p.volume_db = -12.0);
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.speed.rate = 80.0);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01, "{}", a.rate);
}

/// `list` (a playlist) with overrides for item `index`.
fn with_overrides(mut list: Cue, index: usize, o: ItemOverrides) -> Cue {
    if let CueKind::Playlist(p) = &mut list.kind {
        p.items[index].overrides = o;
    }
    list
}

#[test]
fn an_item_gain_plays_below_the_playlist_volume_through_edits_and_fades() {
    let mut list = playlist("1", &["len200.wav", "len300.wav", "len5000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.volume_db = -3.0;
    }
    let gain = ItemOverrides { gain_db: -6.0, ..Default::default() };
    let list = with_overrides(with_overrides(list, 1, gain), 2, gain);
    let id = list.id;
    let mut down = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "the first item plays the playlist's: {}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "the second 6 dB below: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.volume_db = -1.0);
    rig.run(50);
    assert!((level_db(&rig) + 7.0).abs() < 0.01, "an edit keeps it below: {}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) + 16.0).abs() < 0.01, "and a fade: {}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((2, 3)));
    assert!((level_db(&rig) + 16.0).abs() < 0.01, "the next item starts at the fade's: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.items[2].overrides = ItemOverrides::default());
    rig.run(50);
    assert!((level_db(&rig) + 10.0).abs() < 0.01, "a removed gain applies live: {}", level_db(&rig));
}

#[test]
fn an_item_pan_replaces_the_playlists_until_a_pan_cue_moves_it() {
    let mut list = playlist("1", &["len200.wav", "len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.pan = -1.0;
    }
    // The same file twice: only the second entry has its own pan.
    let list = with_overrides(list, 1, ItemOverrides { pan: Some(1.0), ..Default::default() });
    let id = list.id;
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), 0.0, 0.0)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the first item at the playlist's pan");
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert_eq!(frame(&mut rig), [0.0, 0.5], "the second at its own");
    edit_playlist(&mut rig, "1", |p| p.items[1].overrides.pan = Some(0.0));
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.5], "an edited override moves the running item");
    edit_playlist(&mut rig, "1", |p| p.items[1].overrides.pan = Some(1.0));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((2, 3)));
    assert_eq!(frame(&mut rig), [0.5, 0.5], "a pan cue's pan goes on to the next item");
}

#[test]
fn steps_go_on_to_the_next_item_as_steps_and_set_values_as_values() {
    let list = playlist("1", &["len5000.wav", "len5000.wav", "len5000.wav"], 0.0, false);
    let id = list.id;
    let own = ItemOverrides { pan: Some(-1.0), rate: Some(80.0), ..Default::default() };
    let mut rig = Rig::new(vec![with_overrides(list, 1, own)]);
    rig.runner.set_settings(LocalSettings {
        pan_step: 0.5,
        rate_step: 10.0,
        ..rig.runner.settings().clone()
    });
    let settled = |rig: &mut Rig| {
        rig.run(500);
        let a = active_state(rig, "1").unwrap();
        (a.item.map(|i| i.index), a.pan, a.rate)
    };
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PanRight(id));
    rig.act(Action::RateUp(id));
    let (index, pan, rate) = settled(&mut rig);
    assert!(index == Some(0) && (pan - 0.5).abs() < 1e-3 && (rate - 110.0).abs() < 0.01, "{pan} {rate}");
    rig.act(Action::NextItem(id));
    let (index, pan, rate) = settled(&mut rig);
    assert_eq!(index, Some(1));
    assert!((pan + 0.5).abs() < 1e-3, "that far from the item's own pan: {pan}");
    assert!((rate - 90.0).abs() < 0.01, "and from its own rate: {rate}");
    // A value sent (as a pan cue sets one) goes on as that value.
    let now = rig.now();
    rig.runner.control(Control::Pan { cue: id, pan: 0.25, fade: 0.0, relative: false }, now);
    rig.run(100);
    rig.act(Action::NextItem(id));
    let (index, pan, rate) = settled(&mut rig);
    assert_eq!(index, Some(2));
    assert!((pan - 0.25).abs() < 1e-3, "{pan}");
    assert!((rate - 110.0).abs() < 0.01, "the rate step still from the item's own: {rate}");
}

#[test]
fn reset_brings_an_item_back_to_its_own_pan() {
    let list = playlist("1", &["len5000.wav"], 0.0, false);
    let id = list.id;
    let list = with_overrides(list, 0, ItemOverrides { pan: Some(1.0), ..Default::default() });
    let mut reset = Cue::new(CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.0 }));
    reset.number = "3".into();
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.0), reset]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.0]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(frame(&mut rig), [0.0, 0.5], "back to the item's pan, not the playlist's");
}

#[test]
fn an_item_plays_at_its_own_rate_and_fade_in() {
    let list = playlist("1", &["len200.wav", "len5000.wav"], 0.0, false);
    let slow = ItemOverrides { rate: Some(50.0), ..Default::default() };
    let list = with_overrides(list, 0, slow);
    let fade_in = ItemOverrides { fade_in: Some(1.0), ..Default::default() };
    let list = with_overrides(list, 1, fade_in);
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((0, 2)), "200 ms of file at 50 % last 400 ms");
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0);
    edit_playlist(&mut rig, "1", |p| p.speed.rate = 120.0);
    rig.run(20);
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0, "the playlist's rate does not apply to it");
    rig.run(150);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(10);
    assert!((active_state(&rig, "1").unwrap().rate - 120.0).abs() < 0.01, "the next plays the playlist's");
    assert!(level_db(&rig) < -20.0, "fading in: {}", level_db(&rig));
}

#[test]
fn an_item_plays_from_its_own_start_to_its_own_end() {
    let list = playlist("1", &["len1000.wav", "len5000.wav"], 0.0, false);
    let list = with_overrides(list, 0, ItemOverrides { start: 0.3, end: Some(0.5), ..Default::default() });
    let list = with_overrides(list, 1, ItemOverrides { start: 4.0, ..Default::default() });
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "the first item ends after its 200 ms");
    let remaining = active_state(&rig, "1").unwrap().remaining.unwrap();
    assert!(remaining < 1.0, "the second starts at 4 s: {remaining}");
    rig.run(1000);
    assert!(active_state(&rig, "1").is_none(), "and plays to its file's end");
}

#[test]
fn a_playlist_item_without_a_free_voice_keeps_the_chain() {
    let mut show = Show::default();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "W".into(), countdown: None });
    let watch = control(
        "2",
        CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
    );
    let list = with_follow(playlist("1", &["len5000.wav", "len5000.wav"], 0.0, false), FollowWhen::End);
    show.cues = vec![sound("0", "len5000.wav"), list, watch];
    let mut rig = Rig::with_voices(Vec::new(), 1);
    rig.runner.set_show(show);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.runner.take_notices().contains(&Notice::TooManyVoices));
    assert_eq!(rig.active(), ["0"]);
    assert!(rig.runner.state(rig.now()).stopwatches[0].running, "the next cue started");
}

#[test]
fn a_playlist_goes_on_at_the_level_a_stopped_fade_left() {
    let list = playlist("1", &["len400.wav", "len1000.wav"], 0.0, false);
    let mut down = fade("2", Targets::Cues(vec![list.id]), VolumeAction::FadeTo, Some(0.4));
    if let CueKind::Volume(v) = &mut down.kind {
        (v.volume_db, v.curve) = (Some(-40.0), FadeCurve::DECIBEL);
    }
    let id = down.id;
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::StopCue(id));
    rig.run(50);
    let held = level_of(&rig, "1");
    rig.run(300);
    assert_eq!(item(&rig).map(|(index, _)| index), Some(1));
    assert!((level_of(&rig, "1") - held).abs() < 0.05, "{held}");
}

/// `list` (a playlist) with `parts` for item `index`.
fn with_item_parts(mut list: Cue, index: usize, parts: Vec<Part>) -> Cue {
    if let CueKind::Playlist(p) = &mut list.kind {
        p.items[index].parts = parts;
    }
    list
}

#[test]
fn a_playlist_item_with_parts_plays_its_arrangement() {
    // The 1.3 s arrangement of a 2 s file, from 0.2 s of it on: 1.1 s, then the next item.
    let list = with_item_parts(playlist("1", &["len2000.wav", "len500.wav"], 0.0, false), 0, arrangement());
    let list = with_overrides(list, 0, ItemOverrides { start: 0.2, ..Default::default() });
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(item(&rig), Some((0, 2)));
    let left = remaining(&rig).unwrap();
    assert!((left - 1.05).abs() < 0.03, "the arrangement's length from its start: {left}");
    rig.run(1000);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "the next item after the arrangement's end");
}

#[test]
fn a_playlist_item_keeps_its_loudest_part_through_live_edits() {
    let parts = vec![Part::file(0.0, 1.0).gain(6.0), Part::file(1.0, 2.0).gain(-6.0)];
    let mut list = with_item_parts(playlist("1", &["len2000.wav"], 0.0, false), 0, parts);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.volume_db = -12.0;
    }
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 6.0).abs() < 0.01, "with its loudest part: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.volume_db = -10.0);
    rig.run(50);
    assert!((level_db(&rig) + 4.0).abs() < 0.01, "an edit keeps it: {}", level_db(&rig));
}

/// As a sound cue's: a short first part of a playlist's first item holds the next part's start loaded, and the
/// playlist is armed only once both are.
#[test]
fn a_playlist_items_short_first_part_holds_the_next_ones_start_loaded() {
    let parts = vec![Part::file(1.0, 1.5), Part::file(70.0, 80.0)];
    let list = with_item_parts(playlist("1", &["stream.wav"], 0.0, false), 0, parts);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    let hinted = |rig: &Rig| {
        rig.loader.streams.lock().unwrap().iter().any(|d| sorted(d.hints()) == [1000, 70_000 - 5])
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !hinted(&rig) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(hinted(&rig), "both starts held");
    assert!(!rig.runner.is_armed(id), "the second part's start is not loaded");
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    assert!(rig.runner.is_armed(id));
}

#[test]
fn a_playlist_cut_short_while_its_new_last_item_plays_goes_on_to_the_next_cue() {
    let edits: [fn(&mut PlaylistCue); 2] = [|p| p.items.truncate(1), |p| p.looping = false];
    for (looping, edit) in [false, true].into_iter().zip(edits) {
        for at in [FollowWhen::End, FollowWhen::BeforeEnd { secs: 0.1 }] {
            let list = playlist("1", &["len300.wav", "len300.wav"], 0.0, looping);
            let mut rig = Rig::new(vec![with_follow(list, at), sound("2", "len9000.wav")]);
            rig.act(Action::Go);
            // The repeating one in its second item.
            rig.run(if looping { 400 } else { 100 });
            edit_playlist(&mut rig, "1", edit);
            rig.run(300);
            assert_eq!(rig.active(), ["2"], "{looping} {at:?}");
        }
    }
}

/// Moved, with an item put in front of it, or taken out: what plays keeps its own gain, pan and rate.
#[test]
fn an_item_that_plays_keeps_its_settings_when_the_list_is_rearranged() {
    type Edit = fn(&mut PlaylistCue);
    let edits: [(Edit, Option<usize>); 3] = [
        (|p| p.items.swap(0, 1), Some(1)),
        (|p| p.items.insert(0, p.items[1].clone()), Some(1)),
        (|p| drop(p.items.remove(0)), None),
    ];
    for (edit, place) in edits {
        let other = ItemOverrides { gain_db: -20.0, pan: Some(1.0), ..ItemOverrides::default() };
        let list = with_overrides(playlist("1", &["len3000.wav", "len400.wav"], 0.0, false), 1, other);
        let id = list.id;
        let mut rig = Rig::new(vec![list]);
        rig.act(Action::Go);
        rig.run(100);
        let mut show = rig.runner.show().clone();
        let CueKind::Playlist(p) = &mut show.cues[0].kind else { panic!("not a playlist cue") };
        edit(p);
        rig.runner.set_show(show);
        rig.run(100);
        assert!(level_db(&rig).abs() < 0.01, "{place:?}: {}", level_db(&rig));
        assert_eq!(active_state(&rig, "1").unwrap().pan, 0.0);
        assert_eq!(rig.runner.playing_item(id), place);
        // Its playlist's own volume it follows on.
        edit_playlist(&mut rig, "1", |p| p.volume_db = -6.0);
        rig.run(100);
        assert!((level_db(&rig) + 6.0).abs() < 0.01, "{place:?}: {}", level_db(&rig));
    }
}
