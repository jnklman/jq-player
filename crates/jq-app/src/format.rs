//! Display formatting as `app/src/lib/format.ts` does it; numbers follow the language (decimal comma in German,
//! point in English, like `fmtNumber`).

use chrono::Timelike;
use jq_audio::{DEFAULT_DEVICE, SILENT_DEVICE};
use jq_i18n::Lang;

use crate::i18n::t;

/// `fmtNumber`: `value` in the current language, with `digits` decimals (as many as needed if `None`), no grouping.
pub fn number(value: f64, digits: Option<usize>) -> String {
    number_in(jq_i18n::language(), value, digits)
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

/// `fmtSecs`: seconds with one decimal, "5,0 s".
pub fn secs(value: f64) -> String {
    format!("{} s", number(value, Some(1)))
}

/// `clock`: the time of day as `toLocaleTimeString(…, { hour12: false })` writes it in both languages, "20:02:42".
pub fn time_of_day(now: &impl Timelike) -> String {
    format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
}

/// `fmtClock`, a stopwatch's time: "0:07", "12:34", "1:02:03" (whole seconds, rounded down).
pub fn watch_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// `fmtCountdown`: a countdown's time left, rounded up; "−0:12" in overtime.
pub fn countdown(remaining: f64) -> String {
    let secs = (remaining - 1e-6).ceil();
    if secs < 0.0 { format!("\u{2212}{}", watch_time(-secs)) } else { watch_time(secs) }
}

/// `deviceName`: a device's name; the program's own in the current language.
pub fn device_name(name: &str) -> String {
    match name {
        SILENT_DEVICE => t!("device_name.silent"),
        DEFAULT_DEVICE => t!("device_name.default"),
        _ => name.to_owned(),
    }
}

/// `deviceDetail`: a device's description, like [`device_name`].
pub fn device_detail(detail: &str) -> String {
    match detail {
        SILENT_DEVICE => t!("device_name.silent_detail"),
        DEFAULT_DEVICE => t!("device_name.default_detail"),
        _ => detail.to_owned(),
    }
}

/// `shortDevice`: the name without the adapter in parentheses at its end,
/// "Lautsprecher (Realtek High Definition Audio)" → "Lautsprecher".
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
        assert_eq!(number_in(Lang::En, 44.1, None), "44.1");
        assert_eq!(number_in(Lang::De, 44.1, None), "44,1");
        assert_eq!(number_in(Lang::De, 48.0, None), "48");
        assert_eq!(number_in(Lang::De, 2.5, Some(2)), "2,50");
        assert_eq!(secs(5.0).replace(',', "."), "5.0 s");
    }

    #[test]
    fn time_of_day_has_two_digits_each() {
        let time = chrono::NaiveTime::from_hms_opt(8, 5, 9).unwrap();
        assert_eq!(time_of_day(&time), "08:05:09");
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
