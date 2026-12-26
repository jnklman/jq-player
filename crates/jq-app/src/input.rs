//! Numbers typed into fields: a German comma and a typographic minus count, empty means "no value".

use jq_show::round_ms;

/// The number in `text`; `None` if empty or not a number. Plain decimal notation and an exponent, not what Rust's
/// parser also takes ("inf", "NaN").
pub fn parse_number(text: &str) -> Option<f64> {
    let raw = text.trim().replacen(',', ".", 1).replacen('−', "-", 1);
    let unsigned = raw.strip_prefix(['+', '-']).unwrap_or(&raw);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let digits = |part: &str| part.chars().all(|character| character.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            digits(whole) && digits(fraction) && (!whole.is_empty() || !fraction.is_empty())
        }
        None => !mantissa.is_empty() && digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|exponent| {
        let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !exponent.is_empty() && digits(exponent)
    });
    if !mantissa_ok || !exponent_ok {
        return None;
    }
    raw.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// A number as a field shows it, without floating-point noise ("0.30000000000000004" → "0.3"), in the current
/// language's decimal sign as a browser's number input shows it ("2,5" in German); [`parse_number`] reads either back.
pub fn plain_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    // 12 significant digits, then the shortest form of that.
    let magnitude = value.abs().log10().floor() as i32;
    let decimals = (11 - magnitude).max(0) as usize;
    let rounded: f64 = format!("{value:.decimals$}").parse().unwrap_or(value);
    crate::format::number(rounded, None)
}

/// A time typed as minutes, `m:ss` or `h:mm:ss`, in seconds: "15" → 900, "1:30" → 90, "1:00:00" → 3600; `None` for
/// anything else (empty parts, negative or not numbers, more than three parts).
pub fn parse_clock(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 || parts.iter().any(|part| part.trim().is_empty()) {
        return None;
    }
    let numbers: Vec<f64> = parts.iter().map(|part| parse_number(part)).collect::<Option<_>>()?;
    if numbers.iter().any(|number| *number < 0.0) {
        return None;
    }
    let secs = match numbers[..] {
        [minutes] => minutes * 60.0,
        [minutes, seconds] => minutes * 60.0 + seconds,
        [hours, minutes, seconds] => hours * 3600.0 + minutes * 60.0 + seconds,
        _ => return None,
    };
    // (`1e308`: a show with an endless time could not be read again.)
    secs.is_finite().then_some(secs)
}

/// A time typed as seconds, `m:ss` or `h:mm:ss`, in seconds: "90" → 90, "1:30" → 90, "1:00:00" → 3600; `None` for
/// anything else. Unlike [`parse_clock`], a bare number is seconds.
pub fn parse_time(text: &str) -> Option<f64> {
    if text.contains(':') {
        return parse_clock(text);
    }
    parse_number(text).filter(|secs| *secs >= 0.0)
}

/// A time as [`parse_time`] reads it back, to the millisecond: seconds under a minute ("12,5"), else `m:ss` ("1:30",
/// "1:05,25").
pub fn time_text(secs: f64) -> String {
    let secs = round_ms(secs.max(0.0));
    if secs < 60.0 {
        return plain_number(secs);
    }
    let minutes = (secs / 60.0).floor();
    let rest = round_ms(secs - minutes * 60.0);
    let pad = if rest < 10.0 { "0" } else { "" };
    format!("{minutes}:{pad}{}", plain_number(rest))
}

/// `value` within `min`…`max` (either may be left out).
pub fn clamp(value: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    let value = min.map_or(value, |min| value.max(min));
    max.map_or(value, |max| value.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_typed() {
        assert_eq!(parse_number(" 1,5 "), Some(1.5));
        assert_eq!(parse_number("−3"), Some(-3.0));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("2."), Some(2.0));
        assert_eq!(parse_number("1e3"), Some(1000.0));
        for text in ["", "-", ".", "1-2", "inf", "NaN", "0x10", "1_0", "1e", "1,5,5"] {
            assert_eq!(parse_number(text), None, "{text:?}");
        }
    }

    #[test]
    fn numbers_as_shown() {
        // In either language's decimal sign, and read back.
        let dot = |value| plain_number(value).replace(',', ".");
        assert_eq!(dot(0.1 + 0.2), "0.3");
        assert_eq!(dot(-14.0), "-14");
        assert_eq!(dot(2.5), "2.5");
        assert_eq!(dot(0.0), "0");
        assert_eq!(parse_number(&plain_number(2.5)), Some(2.5));
    }

    #[test]
    fn clock_times() {
        assert_eq!(parse_clock("15"), Some(900.0));
        assert_eq!(parse_clock(" 2:30 "), Some(150.0));
        assert_eq!(parse_clock("1:30:00"), Some(5400.0));
        assert_eq!(parse_clock("1,5"), Some(90.0));
        for text in ["", "never", "1:", ":30", "-1:00", "1:2:3:4", "1e308"] {
            assert_eq!(parse_clock(text), None, "{text:?}");
        }
    }

    #[test]
    fn times_read_back() {
        for secs in [0.0, 12.5, 59.999, 60.0, 65.25, 90.0, 3600.5] {
            assert_eq!(parse_time(&time_text(secs)), Some(secs), "{}", time_text(secs));
        }
        assert_eq!(time_text(90.0), "1:30");
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1,5"), Some(1.5));
        assert_eq!(parse_time("1:30"), Some(90.0));
        assert_eq!(parse_time("1:00:00"), Some(3600.0));
        for text in ["", "-5", "1:", "soon"] {
            assert_eq!(parse_time(text), None, "{text:?}");
        }
    }

    #[test]
    fn clamping() {
        assert_eq!(clamp(5.0, Some(0.0), Some(3.0)), 3.0);
        assert_eq!(clamp(-5.0, Some(0.0), None), 0.0);
        assert_eq!(clamp(5.0, None, None), 5.0);
    }
}
