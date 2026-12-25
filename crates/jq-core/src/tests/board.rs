//! The soundboard's buttons and pages.

use super::*;

/// A list of ten cues and a board with two pages of sounds, `buttons` on each.
fn with_board(buttons: usize) -> (Rig, Vec<CueId>, Vec<CueId>) {
    let cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    let mut rig = Rig::new(cues);
    let mut show = rig.runner.show().clone();
    for page in 0..2 {
        let mut made = BoardPage::new(format!("Page {page}"));
        for (i, cell) in made.cells().take(buttons).enumerate() {
            let mut cue = sound("", &format!("len{}.wav", 25_000 + page * 100 + i));
            cue.second_trigger = SecondTrigger::Restart;
            made.buttons.push(BoardButton::own(cell, cue));
        }
        show.soundboard.push(made);
    }
    let ids = |page: usize| show.soundboard[page].buttons.iter().filter_map(BoardButton::cue_id).collect();
    let (first, second) = (ids(0), ids(1));
    rig.runner.set_show(show);
    (rig, first, second)
}

#[test]
fn a_button_plays_beside_the_list_and_restarts() {
    let (mut rig, first, _) = with_board(2);
    rig.wait_armed(first[0]);
    rig.act(Action::Go);
    let playhead = rig.playhead();
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    assert!(rig.runner.take_notices().is_empty());
    assert_eq!(rig.playhead(), playhead);
    let running = |rig: &Rig| rig.runner.state(rig.now()).active;
    assert_eq!(running(&rig).len(), 2, "the list's cue plays on");
    rig.run(500);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    let active = running(&rig);
    assert_eq!(active.len(), 1, "no overlap: {active:?}");
    assert!(active[0].elapsed < 0.2, "from the top");
}

#[test]
fn a_board_sound_leaves_others_alone_unless_it_says_so() {
    let (mut rig, first, _) = with_board(1);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.0, ..Default::default() };
    show.cues[0] = sound("1", "len5000.wav");
    rig.runner.set_show(show.clone());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    assert_eq!(rig.runner.state(rig.now()).active.len(), 2);
    show.cue_mut(first[0]).unwrap().others = Some(show.exclusive.effect());
    rig.runner.set_show(show);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    let active = rig.runner.state(rig.now()).active;
    assert_eq!(active.iter().map(|a| a.cue).collect::<Vec<_>>(), [first[0]]);
}

#[test]
fn a_board_sound_exclusive_on_the_board_replaces_another_and_leaves_the_list() {
    let (mut rig, first, _) = with_board(2);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len5000.wav");
    let listed = show.cues[0].id;
    let board_only = OthersEffect { scope: OthersScope::Board, ..effect(OthersAction::FadeOut, 0.0) };
    show.cue_mut(first[1]).unwrap().others = Some(board_only);
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    rig.act(Action::StartCue(first[1]));
    rig.run(50);
    let mut active: Vec<CueId> = rig.runner.state(rig.now()).active.iter().map(|a| a.cue).collect();
    active.sort_unstable();
    let mut expected = vec![listed, first[1]];
    expected.sort_unstable();
    assert_eq!(active, expected, "the other board sound stopped, the list's plays on");
}

#[test]
fn fading_the_board_leaves_the_list_playing() {
    let (mut rig, first, _) = with_board(2);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len9000.wav");
    let listed = show.cues[0].id;
    show.soundboard[0].buttons.push(BoardButton::link(Cell::new(4, 3), listed));
    rig.runner.set_show(show);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 0.1;
    rig.runner.set_settings(settings);
    for id in [listed, first[0], first[1]] {
        rig.act(Action::StartCue(id));
    }
    rig.run(100);
    rig.act(Action::FadeBoard);
    rig.run(300);
    let active = rig.runner.state(rig.now()).active;
    assert_eq!(active.iter().map(|a| a.cue).collect::<Vec<_>>(), [listed], "also one a button started");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn stopping_the_board_leaves_the_list_playing() {
    let (mut rig, first, second) = with_board(3);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len9000.wav");
    let listed = show.cues[0].id;
    show.soundboard[0].buttons.push(BoardButton::link(Cell::new(4, 3), listed));
    show.cue_mut(first[2]).unwrap().pre_wait = 0.3;
    rig.runner.set_show(show);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 5.0;
    rig.runner.set_settings(settings);
    for id in [listed, first[0], second[0]] {
        rig.act(Action::StartCue(id));
    }
    rig.run(100);
    rig.act(Action::FadeBoard);
    rig.act(Action::StartCue(first[1]));
    rig.act(Action::StartCue(first[2]));
    rig.run(100);
    let state = rig.runner.state(rig.now());
    assert_eq!((state.active.len(), state.waiting.len()), (4, 1), "fading, playing and in its pre-wait");
    rig.act(Action::StopBoard);
    rig.run(50);
    let left = |rig: &Rig| {
        let state = rig.runner.state(rig.now());
        assert!(state.waiting.is_empty());
        state.active.iter().map(|a| a.cue).collect::<Vec<_>>()
    };
    assert_eq!(left(&rig), [listed], "at once, also one a button started");
    rig.run(400);
    assert_eq!(left(&rig), [listed], "nothing follows");
    rig.act(Action::StopBoard);
    rig.run(50);
    assert_eq!(left(&rig), [listed]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn pages_turn_up_to_the_ends_and_stay_open_over_edits() {
    let (mut rig, ..) = with_board(1);
    let pages: Vec<PageId> = rig.runner.show().soundboard.iter().map(|page| page.id).collect();
    let open = |rig: &Rig| rig.runner.state(rig.now()).page;
    assert_eq!(open(&rig), Some(pages[0]));
    rig.act(Action::PagePrev);
    assert_eq!(open(&rig), Some(pages[0]));
    rig.act(Action::PageNext);
    rig.act(Action::PageNext);
    assert_eq!(open(&rig), Some(pages[1]));
    let mut show = rig.runner.show().clone();
    show.soundboard.swap(0, 1);
    rig.runner.set_show(show.clone());
    assert_eq!(open(&rig), Some(pages[1]));
    show.soundboard.remove(0);
    rig.runner.set_show(show);
    assert_eq!(open(&rig), Some(pages[0]), "the first once it is gone");
    rig.act(Action::OpenPage(pages[1]));
    assert_eq!(open(&rig), Some(pages[0]));
}

#[test]
fn the_open_page_is_loaded_first_when_memory_is_short() {
    let (mut rig, first, second) = with_board(6);
    let mut settings = rig.runner.settings().clone();
    settings.preload_memory_mb = 2;
    rig.runner.set_settings(settings);
    rig.wait_armed(first[5]);
    assert!(!rig.runner.is_armed(second[0]), "no room");
    rig.act(Action::PageNext);
    rig.act(Action::PagePrev);
    rig.act(Action::PageNext);
    rig.run(100);
    assert!(rig.runner.is_armed(first[5]), "only once the page stays open");
    rig.run(300);
    rig.wait_armed(second[5]);
    assert!(!rig.runner.is_armed(first[5]));
}

#[test]
fn where_a_go_to_button_leads_is_loaded() {
    let mut cues: Vec<Cue> = (1..=9).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.push(sound("10", "len800.wav"));
    let target = cues[9].id;
    let mut rig = Rig::new(cues);
    let mut show = rig.runner.show().clone();
    let goto = Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: false }));
    let button = goto.id;
    let mut page = BoardPage::new("Page".into());
    page.buttons.push(BoardButton::own(Cell::new(0, 0), goto));
    show.soundboard.push(page);
    rig.runner.set_show(show);
    rig.wait_armed(target);
    rig.act(Action::StartCue(button));
    assert_eq!(rig.playhead().as_deref(), Some("10"));
}

#[test]
fn midi_presses_buttons_and_opens_pages() {
    let (mut rig, first, _) = with_board(1);
    let mut show = rig.runner.show().clone();
    let trigger = MidiTrigger::Note { channel: 0, note: 60 };
    let listed = show.cues[4].id;
    show.cues[4].midi_trigger = Some(trigger);
    let mut button = BoardButton::link(Cell::new(1, 0), listed);
    let ButtonContent::Link(link) = &mut button.content else { unreachable!() };
    link.midi_trigger = Some(trigger);
    show.soundboard[0].buttons.push(button);
    let own = show.cue_mut(first[0]).unwrap();
    (own.midi_trigger, own.release_trigger) = (Some(trigger), true);
    let mut fade = BoardButton::action(Cell::new(2, 0), BoardAction::FadeAll);
    let ButtonContent::Action(action) = &mut fade.content else { unreachable!() };
    action.midi_trigger = Some(trigger);
    show.soundboard[0].buttons.push(fade);
    show.soundboard[1].midi_trigger = Some(trigger);
    let page = show.soundboard[1].id;
    let actions = |pressed| midi::actions(&show, &[], midi::MidiEvent { trigger, pressed });
    assert_eq!(
        actions(true),
        [Action::FadeAll, Action::StartCue(listed), Action::StartCue(first[0]), Action::OpenPage(page)],
        "what fades out first, a cue and the button that starts it once"
    );
    assert_eq!(actions(false), [], "who pressed lets go of it");
    rig.runner.set_show(show);
}
