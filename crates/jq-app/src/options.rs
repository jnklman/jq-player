//! Selection lists used more than once (`app/src/lib/options.ts`); only what ported regions use.

use jq_show::{Repeat, Show};

use crate::i18n::t;
use crate::widgets::{Choice, Toggle};

/// The show's outputs (`outputOptions`).
pub fn output_choices(show: &Show) -> Vec<Choice<String>> {
    show.outputs.iter().map(|output| Choice::new(output.id.clone(), output.name.clone())).collect()
}

/// The kind of a loop or repeat count (`CountKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CountKind {
    Off,
    Times,
    Forever,
}

/// A count's kind; a count of 0 or 1 is "off" (`countKind`).
pub fn count_kind(count: Repeat) -> CountKind {
    match count {
        Repeat::Forever => CountKind::Forever,
        Repeat::Times(times) if times > 1 => CountKind::Times,
        _ => CountKind::Off,
    }
}

/// The count a newly chosen kind starts with; `current` is kept if it already is a number of times (`countOf`).
pub fn count_of(kind: CountKind, current: Repeat) -> Repeat {
    match kind {
        CountKind::Forever => Repeat::Forever,
        CountKind::Off => Repeat::Off,
        CountKind::Times if count_kind(current) == CountKind::Times => current,
        CountKind::Times => Repeat::Times(2),
    }
}

/// A sound cue's loop count (`loopOptions`).
#[allow(dead_code, reason = "the sound tab's loop row, a later step of the inspector")]
pub fn loop_options() -> Vec<Toggle<CountKind>> {
    vec![
        Toggle { value: CountKind::Off, label: t!("options.off").into() },
        Toggle { value: CountKind::Times, label: t!("options.loop.times").into() },
        Toggle { value: CountKind::Forever, label: t!("options.loop.forever").into() },
    ]
}

/// The GOs a cue's repeat takes (`repeatOptions`).
#[allow(dead_code, reason = "the flow tab's repeat row, a later step of the inspector")]
pub fn repeat_options() -> Vec<Toggle<CountKind>> {
    vec![
        Toggle { value: CountKind::Off, label: t!("options.off").into() },
        Toggle { value: CountKind::Times, label: t!("options.repeat.times").into() },
        Toggle { value: CountKind::Forever, label: t!("options.repeat.forever").into() },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_have_kinds_and_keep_their_number() {
        assert_eq!(count_kind(Repeat::Off), CountKind::Off);
        assert_eq!(count_kind(Repeat::Times(1)), CountKind::Off);
        assert_eq!(count_kind(Repeat::Times(3)), CountKind::Times);
        assert_eq!(count_kind(Repeat::Forever), CountKind::Forever);
        assert_eq!(count_of(CountKind::Times, Repeat::Times(5)), Repeat::Times(5));
        assert_eq!(count_of(CountKind::Times, Repeat::Forever), Repeat::Times(2));
        assert_eq!(count_of(CountKind::Off, Repeat::Times(5)), Repeat::Off);
        assert_eq!(count_of(CountKind::Forever, Repeat::Off), Repeat::Forever);
    }
}
