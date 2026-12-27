//! Display formatting; numbers follow the language (decimal comma in German, point in English, see [`number`]).

use jiff::civil;
use jq_audio::{DEFAULT_DEVICE, SILENT_DEVICE};
use jq_i18n::Lang;
use jq_show::{LevelLimits, MidiMessage, MidiTrigger};

use crate::i18n::t;
use crate::midi::msc_name;

/// `parts` in one line with a dot between them, leaving out empty ones.
pub fn joined(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

/// `value` in the current language, with `digits` decimals (as many as needed if `None`), no grouping.
pub fn number(value: f64, digits: Option<usize>) -> String {
    number_in(crate::i18n::language(), value, digits)
}

fn number_in(lang: Lang, value: f64, digits: Option<usize>) -> String {
    let text = match digits {
        Some(digits) => format!("{value:.digits$}"),
        None => format!("{value}"),
    };
    match lang {
        Lang::De => text.replace('.', ","),
        Lang::En => text,
    }
}

/// Seconds with one decimal, "5,0 s".
pub fn secs(value: f64) -> String {
    format!("{} s", number(value, Some(1)))
}

/// A position in a file to the millisecond, "1:05,250", "12,500 s".
pub fn position(secs: f64) -> String {
    let total = (secs.max(0.0) * 1000.0).round() / 1000.0;
    let minutes = (total / 60.0).floor();
    let rest = number(total - minutes * 60.0, Some(3));
    if minutes > 0.0 { format!("{minutes}:{rest:0>6}") } else { format!("{rest} s") }
}

/// A time: "12,5 s" under a minute, "1:05" from there; "∞" for an unknown or endless time.
pub fn time(secs: Option<f64>) -> String {
    let Some(secs) = secs.filter(|secs| secs.is_finite()) else {
        return "∞".to_owned();
    };
    let total = secs.max(0.0);
    // Rounded to the shown precision first, so 59.96 s turns over to "1:00" instead of printing "60.0 s".
    let tenths = (total * 10.0).round() / 10.0;
    if tenths < 60.0 {
        return format!("{} s", number(tenths, Some(1)));
    }
    let whole = total.round() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

/// Elapsed and remaining time of a running cue as [`time`] writes them, turning over together (the remaining time
/// rounded up, the elapsed time on a grid shifted by the fraction of a step in the cue's length).
pub fn running(elapsed: f64, remaining: Option<f64>) -> (String, String) {
    const EPS: f64 = 1e-6;
    let per_sec = |secs: f64| if secs < 60.0 { 10.0 } else { 1.0 };
    let steps = per_sec(elapsed);
    let remaining = remaining.filter(|remaining| remaining.is_finite());
    let shift = remaining.map_or(0.0, |remaining| {
        let total = (elapsed + remaining) * steps;
        (total - EPS).ceil() - total
    });
    let shown = (elapsed * steps + shift + EPS).floor() / steps;
    let Some(remaining) = remaining else {
        return (time(Some(shown)), time(None));
    };
    let down = per_sec(remaining);
    (time(Some(shown)), time(Some((remaining * down - EPS).ceil() / down)))
}

/// Whether a running cue shows the warning colour: from `warning` seconds before its end (0: never).
pub fn near_end(remaining: Option<f64>, warning: f64) -> bool {
    remaining.is_some_and(|remaining| warning > 0.0 && remaining <= warning)
}

/// Channels of a device in one text: "3/4".
pub fn channel_list(channels: &[usize]) -> String {
    channels.iter().map(usize::to_string).collect::<Vec<_>>().join("/")
}

/// A level: "−3,0 dB", "+1,5 dB", "0,0 dB"; "−∞ dB" for silence.
pub fn db(db: Option<f64>) -> String {
    let Some(db) = db.filter(|db| db.is_finite() && *db > -120.0) else {
        return "\u{2212}∞ dB".to_owned();
    };
    let tenths = (db * 10.0).round() / 10.0;
    let sign = if tenths < 0.0 {
        "\u{2212}"
    } else if tenths > 0.0 {
        "+"
    } else {
        ""
    };
    format!("{sign}{} dB", number(tenths.abs(), Some(1)))
}

/// A loudness: "−18,3 LUFS"; "−∞ LUFS" for silence.
pub fn lufs(lufs: Option<f64>) -> String {
    let Some(lufs) = lufs.filter(|lufs| lufs.is_finite()) else {
        return "\u{2212}∞ LUFS".to_owned();
    };
    let tenths = (lufs * 10.0).round() / 10.0;
    let sign = if tenths < 0.0 { "\u{2212}" } else { "" };
    format!("{sign}{} LUFS", number(tenths.abs(), Some(1)))
}

/// A level's share of a meter from the show's floor to its ceiling, 0…1.
pub fn meter(db: Option<f64>, limits: LevelLimits) -> f64 {
    let Some(db) = db.filter(|db| db.is_finite() && *db > limits.min_db) else {
        return 0.0;
    };
    ((db - limits.min_db) / (limits.max_db - limits.min_db)).clamp(0.0, 1.0)
}

/// A note's name with its octave, "C4" (German calls the B natural "H").
fn note_name(note: u8) -> String {
    let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#"];
    let name = names.get(usize::from(note % 12)).map_or_else(|| t!("midi.note_b"), |name| (*name).to_owned());
    format!("{name}{}", i32::from(note / 12) - 1)
}

/// A MIDI trigger: "Note C4 · Channel 1", "CC 64 · Channel 10", "Program 5 · Channel 2".
pub fn midi_trigger(trigger: &MidiTrigger) -> String {
    let channel = |channel: &u8| t!("midi.channel", channel = u32::from(*channel) + 1);
    match trigger {
        MidiTrigger::Cc { channel: at, controller } => format!("CC {controller} · {}", channel(at)),
        MidiTrigger::Program { channel: at, program } => {
            format!("{} {program} · {}", t!("midi.program"), channel(at))
        }
        MidiTrigger::Note { channel: at, note } => {
            format!("{} {} · {}", t!("midi.note"), note_name(*note), channel(at))
        }
    }
}

/// [`midi_trigger`] for tight spaces: "C4 · Ch 1", "CC 64 · Ch 10", "PC 5 · Ch 2".
pub fn midi_trigger_short(trigger: &MidiTrigger) -> String {
    let channel = |channel: &u8| t!("midi.channel_short", channel = u32::from(*channel) + 1);
    match trigger {
        MidiTrigger::Cc { channel: at, controller } => format!("CC {controller} · {}", channel(at)),
        MidiTrigger::Program { channel: at, program } => {
            format!("{} {program} · {}", t!("midi.program_short"), channel(at))
        }
        MidiTrigger::Note { channel: at, note } => format!("{} · {}", note_name(*note), channel(at)),
    }
}

/// A MIDI message: "PC 5 · Channel 1", "MSC GO 12.5".
pub fn midi_message(message: &MidiMessage) -> String {
    let channel = |channel: &u8| t!("midi.channel", channel = u32::from(*channel) + 1);
    match message {
        MidiMessage::ProgramChange { channel: at, program } => format!("PC {program} · {}", channel(at)),
        MidiMessage::ControlChange { channel: at, controller, value } => {
            format!("CC {controller}={value} · {}", channel(at))
        }
        MidiMessage::NoteOn { channel: at, note, .. } => {
            format!("{} · {}", t!("midi.note_on", note = note), channel(at))
        }
        MidiMessage::NoteOff { channel: at, note } => {
            format!("{} · {}", t!("midi.note_off", note = note), channel(at))
        }
        MidiMessage::Msc { command, cue, .. } => {
            let command = msc_name(*command);
            let cue = if cue.is_empty() { t!("midi.msc_next") } else { cue.clone() };
            format!("MSC {command} {cue}").trim().to_owned()
        }
    }
}

/// The time of day on a 24-hour clock, the same in both languages: "20:02:42".
pub fn time_of_day(now: civil::Time) -> String {
    format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
}

/// A moment (milliseconds since 1970) in local time as date and time are written in the language:
/// "12/7/2026, 2:03:22 PM", "7.12.2026, 14:03:22".
pub fn date_time(millis: u64) -> String {
    local(millis).map_or_else(String::new, |at| date_time_in(crate::i18n::language(), at))
}

/// A moment (milliseconds since 1970) in local time in the language, with a shorter date and no seconds:
/// "Dec 7, 2026, 2:03 PM", "07.12.2026, 14:03".
pub fn date_time_short(millis: u64) -> String {
    local(millis).map_or_else(String::new, |at| date_time_short_in(crate::i18n::language(), at))
}

/// A moment (milliseconds since 1970) in local time; `None` if it is out of range.
fn local(millis: u64) -> Option<civil::DateTime> {
    let at = jiff::Timestamp::from_millisecond(i64::try_from(millis).ok()?).ok()?;
    Some(at.to_zoned_datetime(jiff::tz::TimeZone::system()).datetime())
}

fn date_time_short_in(lang: Lang, at: civil::DateTime) -> String {
    match lang {
        Lang::De => at.strftime("%d.%m.%Y, %H:%M").to_string(),
        // jiff writes English month names whatever the system's locale.
        Lang::En => at.strftime("%b %-d, %Y, %-I:%M %p").to_string(),
    }
}

fn date_time_in(lang: Lang, at: civil::DateTime) -> String {
    match lang {
        Lang::De => at.strftime("%-d.%-m.%Y, %H:%M:%S").to_string(),
        Lang::En => at.strftime("%-m/%-d/%Y, %-I:%M:%S %p").to_string(),
    }
}

/// A stopwatch's time: "0:07", "12:34", "1:02:03" (whole seconds, rounded down).
pub fn watch_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// A countdown's time left, rounded up; "−0:12" in overtime.
pub fn countdown(remaining: f64) -> String {
    let secs = (remaining - 1e-6).ceil();
    if secs < 0.0 { format!("\u{2212}{}", watch_time(-secs)) } else { watch_time(secs) }
}

/// A size on disk, "3,4 MB" below 10 MB, whole megabytes from there.
pub fn megabytes(bytes: u64) -> String {
    let tenths = (bytes as f64 / f64::from(1u32 << 20) * 10.0).round() / 10.0;
    if tenths < 10.0 { format!("{} MB", number(tenths, Some(1))) } else { format!("{} MB", tenths.round()) }
}

/// What files take, or what is left on a drive: [`megabytes`], and gigabytes from 1000 MB, "9,4 GB".
pub fn file_size(bytes: u64) -> String {
    let tenths = (bytes as f64 / f64::from(1u32 << 30) * 10.0).round() / 10.0;
    if bytes < 1000 << 20 {
        megabytes(bytes)
    } else {
        format!("{} GB", number(tenths, Some(usize::from(tenths < 100.0))))
    }
}

/// A device's default format, "48000 Hz, 2 channels, F32".
pub fn default_config(config: &jq_audio::DefaultConfig) -> String {
    t!(
        "device_name.default_config",
        rate = config.sample_rate,
        channels = config.channels,
        format = config.sample_format.as_str()
    )
}

/// A device's name; the program's own in the current language.
pub fn device_name(name: &str) -> String {
    match name {
        SILENT_DEVICE => t!("device_name.silent"),
        DEFAULT_DEVICE => t!("device_name.default"),
        _ => name.to_owned(),
    }
}

/// A device's description, like [`device_name`].
pub fn device_detail(detail: &str) -> String {
    match detail {
        SILENT_DEVICE => t!("device_name.silent_detail"),
        DEFAULT_DEVICE => t!("device_name.default_detail"),
        _ => detail.to_owned(),
    }
}

/// A device's name without the adapter in parentheses at its end, "Lautsprecher (Realtek High Definition Audio)" →
/// "Lautsprecher".
pub fn short_device(name: &str) -> String {
    let named = device_name(name);
    let short = named
        .strip_suffix(')')
        .and_then(|rest| rest.rfind('(').map(|at| (rest, at)))
        .filter(|(rest, at)| !rest[at + 1..].contains(')'))
        .map(|(rest, at)| rest[..at].trim_end());
    match short {
        Some(short) if !short.is_empty() => short.to_owned(),
        _ => named,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_language() {
        let at = civil::date(2026, 12, 7).at(14, 3, 22, 0);
        assert_eq!(date_time_in(Lang::En, at), "12/7/2026, 2:03:22 PM");
        assert_eq!(date_time_in(Lang::De, at), "7.12.2026, 14:03:22");
        assert_eq!(date_time_short_in(Lang::En, at), "Dec 7, 2026, 2:03 PM");
        assert_eq!(date_time_short_in(Lang::De, at), "07.12.2026, 14:03");
        assert_eq!(date_time(u64::MAX), "");
        assert_eq!(number_in(Lang::En, 44.1, None), "44.1");
        assert_eq!(number_in(Lang::De, 44.1, None), "44,1");
        assert_eq!(number_in(Lang::De, 48.0, None), "48");
        assert_eq!(number_in(Lang::De, 2.5, Some(2)), "2,50");
        assert_eq!(secs(5.0).replace(',', "."), "5.0 s");
    }

    #[test]
    fn sizes_on_disk() {
        assert_eq!(megabytes(0).replace(',', "."), "0.0 MB");
        assert_eq!(megabytes(3 << 20).replace(',', "."), "3.0 MB");
        assert_eq!(megabytes(120 << 20), "120 MB");
        assert_eq!(file_size(999 << 20), "999 MB");
        assert_eq!(file_size(1000 << 20).replace(',', "."), "1.0 GB");
        assert_eq!(file_size(1200 << 30), "1200 GB");
    }

    #[test]
    fn cue_times() {
        let dot = |text: String| text.replace(',', ".");
        assert_eq!(dot(time(Some(12.46))), "12.5 s");
        assert_eq!(time(Some(59.96)), "1:00");
        assert_eq!(time(Some(83.4)), "1:23");
        assert_eq!(time(None), "∞");
        assert_eq!(time(Some(f64::INFINITY)), "∞");
        let (elapsed, remaining) = running(1.0, Some(2.05));
        assert_eq!((dot(elapsed), dot(remaining)), ("1.0 s".to_owned(), "2.1 s".to_owned()));
        assert_eq!(running(3.0, None).1, "∞");
        assert!(near_end(Some(4.0), 10.0) && !near_end(Some(4.0), 0.0) && !near_end(None, 10.0));
    }

    #[test]
    fn levels_and_midi() {
        assert_eq!(db(Some(-3.04)).replace(',', "."), "\u{2212}3.0 dB");
        assert_eq!(db(Some(1.5)).replace(',', "."), "+1.5 dB");
        assert_eq!(db(Some(-0.01)).replace(',', "."), "0.0 dB");
        assert_eq!(db(None), "\u{2212}∞ dB");
        assert_eq!(lufs(Some(-18.26)).replace(',', "."), "\u{2212}18.3 LUFS");
        assert_eq!(lufs(None), "\u{2212}∞ LUFS");
        let limits = LevelLimits { max_db: 0.0, min_db: -60.0 };
        assert_eq!(meter(Some(-30.0), limits), 0.5);
        assert_eq!(meter(Some(-70.0), limits), 0.0);
        assert_eq!(meter(Some(6.0), limits), 1.0);
        assert_eq!(meter(None, limits), 0.0);
        assert!(midi_trigger(&MidiTrigger::Note { channel: 0, note: 60 }).contains("C4"));
        assert!(midi_trigger(&MidiTrigger::Note { channel: 0, note: 71 }).contains(&t!("midi.note_b")));
        assert!(
            midi_message(&MidiMessage::ControlChange { channel: 9, controller: 64, value: 127 })
                .starts_with("CC 64=127")
        );
    }

    #[test]
    fn time_of_day_has_two_digits_each() {
        let time = civil::time(8, 5, 9, 0);
        assert_eq!(time_of_day(time), "08:05:09");
    }

    #[test]
    fn watch_times() {
        assert_eq!(watch_time(7.9), "0:07");
        assert_eq!(watch_time(-1.0), "0:00");
        assert_eq!(watch_time(754.0), "12:34");
        assert_eq!(watch_time(3723.0), "1:02:03");
        assert_eq!(countdown(12.0), "0:12");
        assert_eq!(countdown(11.2), "0:12");
        assert_eq!(countdown(0.0), "0:00");
        assert_eq!(countdown(-12.0), "\u{2212}0:12");
    }

    #[test]
    fn short_device_drops_the_adapter() {
        assert_eq!(short_device("Lautsprecher (Realtek High Definition Audio)"), "Lautsprecher");
        assert_eq!(short_device("Plain"), "Plain");
        assert_eq!(short_device("(Only)"), "(Only)");
        assert_eq!(short_device("A (b) c"), "A (b) c");
    }
}
