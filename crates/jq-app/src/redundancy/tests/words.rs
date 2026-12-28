use std::collections::HashSet;

use jq_backend::redundancy::{
    Crossed, Failure, Hears, Limit, Limits, LinkState, Lost, MediaProblem, NoFolder, NotReady, PairingError,
    Refusal, Sends, Silence,
};
use jq_core::{Commanded, RedundancyRole};
use jq_i18n::{Detail, Lang};

use super::super::fixtures::*;
use super::super::texts::*;

fn detail() -> Detail {
    Detail::text("no route to host")
}

/// Every kind of a list in words of its own, in both languages.
fn worded(what: &str, words: impl Fn() -> Vec<String>) {
    for lang in [Lang::En, Lang::De] {
        crate::i18n::testing::speak(lang);
        let words = words();
        for word in &words {
            let is_text = !word.is_empty() && !word.contains("redundancy.") && !word.contains('{');
            assert!(is_text, "{what} in {lang:?}: {word:?}");
        }
        let different: HashSet<_> = words.iter().collect();
        assert_eq!(different.len(), words.len(), "{what} in {lang:?}: {words:?}");
    }
}

#[test]
fn every_kind_has_words_in_both_languages() {
    let lacks = || {
        let lacks = [
            NotReady::NoAddress,
            NotReady::NotPaired,
            NotReady::NotConnected,
            NotReady::NoShow,
            NotReady::Undecided,
            NotReady::Question,
            NotReady::Show,
            NotReady::PlaysOn,
            NotReady::MediaMissing(3),
            NotReady::MediaUnread,
            NotReady::Folder,
            NotReady::MediaWrong(3),
            NotReady::MediaCopying { files: 3, bytes: 5_000_000 },
            NotReady::MediaFailed(3),
            NotReady::NotLoaded,
            NotReady::NextMissing,
            NotReady::NoAudio,
        ];
        lacks.into_iter().map(not_ready).collect()
    };
    worded("what the backup lacks", lacks);
    let losses =
        [Lost::Left, Lost::Closed, Lost::Silent, Lost::TooSlow, Lost::Broken, Lost::Overrun, Lost::Replaced];
    worded("a lost connection", || losses.into_iter().map(lost_text).collect());
    let refusals = || {
        [
            Refusal::Version { theirs: "2.0.0".into() },
            Refusal::NotPaired,
            Refusal::WrongKey,
            Refusal::Busy,
            Refusal::SameMachine,
        ]
    };
    worded("a refusal", || refusals().iter().map(refusal_text).collect());
    let pairing = [
        PairingError::WrongCode { left: 0 },
        PairingError::WrongCode { left: 1 },
        PairingError::WrongCode { left: 3 },
        PairingError::NotOpen,
        PairingError::Refused { why: Refusal::Busy },
        PairingError::Unreachable { error: detail() },
        PairingError::Cut,
    ];
    worded("why pairing failed", || pairing.iter().map(pairing_error_text).collect());
    let links = [
        LinkState::Off,
        LinkState::Listening,
        LinkState::NotListening(detail()),
        LinkState::Connecting,
        LinkState::Unreachable(detail()),
        LinkState::Refused(Refusal::NotPaired),
        LinkState::Connected,
        LinkState::Lost(Lost::Closed),
    ];
    worded("the connection", || {
        let mut state = primary();
        links
            .iter()
            .map(|link| {
                state.link = link.clone();
                link_text(&state).1
            })
            .collect()
    });
    let failures = [
        Failure::Crashed,
        Failure::Silent,
        Failure::Dead,
        Failure::Hangs,
        Failure::SoundLost,
        Failure::SoundStands,
        Failure::ToneGone,
    ];
    worded("a failure", || {
        failures.into_iter().map(|failure| failure_question(failure, "FOH-1", evening()).1).collect()
    });
    let problems = [
        MediaProblem::Unwritable(detail()),
        MediaProblem::NoSpace { needed: 9_400_000_000, free: 1_000_000 },
        MediaProblem::Unreadable(detail()),
        MediaProblem::Corrupt,
        MediaProblem::SameName,
        MediaProblem::LinkedOut,
    ];
    worded("a problem with a file", || problems.iter().map(problem_text).collect());
    let folders =
        [NoFolder::Unwritable(detail()), NoFolder::NoSpace { needed: 9_400_000_000, free: 1_000_000 }];
    worded("a problem with a folder", || folders.iter().map(no_folder_text).collect());
    let silences = [
        Silence::NoChannelSet,
        Silence::NoShow,
        Silence::NoDevice,
        Silence::NoChannel { channels: 2 },
        Silence::StoodDown,
        Silence::Preparing,
        Silence::Meeting,
        Silence::BackupPlaysOn,
        Silence::Hung,
    ];
    worded("the own tone", || {
        let sends = silences.into_iter().map(Sends::Off).chain([Sends::On]);
        sends.map(|sends| sends_text(sends).1).collect()
    });
    let hears = [
        Hears::Nothing,
        Hears::Other,
        Hears::Both,
        Hears::Itself,
        Hears::Gone,
        Hears::Stopped,
        Hears::Unsure,
    ];
    worded("the other tone", || hears.into_iter().map(|hears| hears_text(hears, "FOH-1").1).collect());
    let crossed = [Crossed::Bus("Main".into()), Crossed::Preview];
    worded("what is on the tone's channel", || crossed.iter().map(crossed_text).collect());
    let roles = [RedundancyRole::Standalone, RedundancyRole::Primary, RedundancyRole::Backup];
    worded("a role", || roles.into_iter().map(role_name).collect());
}

#[test]
fn every_command_has_words_in_both_languages() {
    let view = show();
    let cue = view.show.cues[2].id;
    let model = model(view, true);
    let commands = [
        Commanded::Go(cue),
        Commanded::Start(cue),
        Commanded::Stop(cue),
        Commanded::Fade(cue),
        Commanded::Pause(cue),
        Commanded::Resume(cue),
        Commanded::Load(cue),
        Commanded::Oops(cue),
        Commanded::PauseAll,
        Commanded::ResumeAll,
        Commanded::StopAll,
        Commanded::FadeAll,
        Commanded::Panic,
        Commanded::ResetShow,
        Commanded::Playhead(Some(cue)),
        Commanded::Playhead(None),
        Commanded::Other,
    ];
    worded("a command", || commands.into_iter().map(|what| commanded_text(what, Some(&model))).collect());
    worded("messages", || unsent(&model.view).iter().map(|unsent| message_text(&unsent.message)).collect());
}

/// Whose limit it is: the smaller one counts, and without one everything goes.
#[test]
fn limits_say_whose_they_are() {
    crate::i18n::testing::speak(Lang::En);
    let limits = |reverbs: (Option<usize>, Option<usize>)| Limits {
        reverbs: Limit { own: reverbs.0, other: reverbs.1 },
        stretchers: Limit { own: Some(20), other: Some(20) },
    };
    let text = |reverbs, short| limits_text(&limits(reverbs), "FOH-2", short);
    assert_eq!(text((Some(9), Some(6)), false), ["Reverbs limited to 6 by FOH-2 (9 here)"]);
    assert_eq!(text((Some(9), Some(6)), true), ["Limits reverbs to 6 (9 here)"]);
    assert_eq!(text((Some(6), Some(9)), false), ["Reverbs limited to 6 (9 on FOH-2)"]);
    assert_eq!(text((Some(6), Some(9)), true), [""; 0]);
    assert_eq!(text((None, None), false), [""; 0]);
}
