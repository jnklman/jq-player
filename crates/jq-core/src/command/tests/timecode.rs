//! Timecode by command: of sound cues and of timecode cues.

use jq_show::{FrameRate, OnPass, SoundTimecode, TimecodeCue, TimecodeStart};

use super::*;

fn of_sound(show: &Show) -> Option<SoundTimecode> {
    show.cues.iter().find_map(|cue| match &cue.kind {
        CueKind::Sound(sound) => Some(sound.timecode),
        _ => None,
    })?
}

fn of_cue(show: &Show) -> TimecodeCue {
    let found = show.cues.iter().find_map(|cue| match &cue.kind {
        CueKind::Timecode(timecode) => Some(*timecode),
        _ => None,
    });
    found.unwrap()
}

#[test]
fn a_sound_cue_gets_timecode_and_loses_it() {
    let mut show = all_types();
    let wrong = editing().check(&show, "cue sound set timecode-pass run-on");
    assert_eq!(wrong, Err(Problem::NoneHas { field: Field::TimecodePass }), "it sends none");
    done(&mut show, "cue sound set timecode 10:00:00:00 and timecode-pass run-on").unwrap();
    let timecode = of_sound(&show).unwrap();
    assert_eq!((timecode.start.to_string().as_str(), timecode.on_pass), ("10:00:00:00", OnPass::RunOn));
    // Another start leaves the rest.
    done(&mut show, "cue sound set timecode 2:30").unwrap();
    let timecode = of_sound(&show).unwrap();
    assert_eq!((timecode.start.to_string().as_str(), timecode.on_pass), ("02:30:00:00", OnPass::RunOn));
    let now = editing().next(&show, "cue sound set timecode ");
    assert_eq!(now, ["02:30:00:00", "none"]);
    done(&mut show, "cue sound set timecode none").unwrap();
    assert_eq!(of_sound(&show), None);
}

#[test]
fn a_timecode_cue_starts_at_an_address_or_sends_the_time_of_day() {
    let mut show = all_types();
    done(&mut show, "cue tc set timecode time-of-day and duration 1:30").unwrap();
    assert_eq!(of_cue(&show), TimecodeCue { start: TimecodeStart::TimeOfDay, duration: Some(90.0) });
    done(&mut show, "cue tc set timecode 23:59:59:24 and duration forever").unwrap();
    assert_eq!((of_cue(&show).start.to_string().as_str(), of_cue(&show).duration), ("23:59:59:24", None));
    for (line, field) in [
        ("cue sound set timecode time-of-day", Field::Timecode),
        ("cue tc set timecode none", Field::Timecode),
        ("cue tc set second-trigger exit-loop", Field::SecondTrigger),
        ("cue tc set second-trigger fade", Field::SecondTrigger),
    ] {
        assert_eq!(editing().check(&show, line), Err(Problem::CannotBe { field }), "{line}");
    }
    for line in ["cue tc set volume -6", "cue wait set timecode 1:00:00:00", "cue live set timecode 1"] {
        assert!(matches!(editing().check(&show, line), Err(Problem::NoneHas { .. })), "{line}");
    }
    let kept = editing().check(&show, "cue tc set keep-loaded on");
    assert_eq!(kept, Err(Problem::NoneHas { field: Field::KeepLoaded }), "it has no file");
    assert!(editing().check(&show, "cue tc set timecode 24:00:00:00").is_err());
}

/// What the show's rate does not count would be sent as something else.
#[test]
fn an_address_is_taken_as_the_rate_counts_it() {
    let mut show = all_types();
    done(&mut show, "cue tc set timecode 1:00:00:29").unwrap();
    assert_eq!(of_cue(&show).start.to_string(), "01:00:00:24");
    show.timecode_rate = FrameRate::F29_97Drop;
    done(&mut show, "cue tc set timecode 1:01:00:00").unwrap();
    assert_eq!(of_cue(&show).start.to_string(), "01:01:00:02");
}

#[test]
fn a_timecode_cue_is_played_as_others_but_has_no_level() {
    let show = all_types();
    let at = show.cues.iter().position(|cue| cue.number == "tc").unwrap();
    let playing = Now { running: vec![at], ..Now::default() };
    for line in ["pause", "resume", "stop", "fade over 3"] {
        assert!(playing.check(&show, &format!("cue tc {line}")).is_ok(), "{line}");
    }
    assert!(playing.check(&show, "cue tc live volume -6").is_err());
    assert!(playing.check(&show, "cue tc jump to 5").is_err());
}
