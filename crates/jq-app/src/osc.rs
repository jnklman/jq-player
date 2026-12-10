//! OSC arguments as typed in the inspector: `1` int, `1.0` or `0,5` float, anything else text; text with spaces (or
//! that looks like a number) in quotes.

use jq_show::OscArg;

/// `-?\d+`.
fn is_int(token: &str) -> bool {
    let digits = token.strip_prefix('-').unwrap_or(token);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// `-?(\d+[.,]\d*|[.,]\d+)(e[+-]?\d+)?` (case-insensitive).
fn is_float(token: &str) -> bool {
    let body = token.strip_prefix('-').unwrap_or(token);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let Some(at) = mantissa.find(['.', ',']) else {
        return false;
    };
    let (whole, fraction) = (&mantissa[..at], &mantissa[at + 1..]);
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let mantissa_ok = digits(whole) && digits(fraction) && (!whole.is_empty() || !fraction.is_empty());
    let exponent_ok = exponent.is_none_or(|exponent| {
        let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !unsigned.is_empty() && digits(unsigned)
    });
    mantissa_ok && exponent_ok
}

/// The tokens of `text` (`/"[^"]*"|\S+/g`): a quoted text (spaces included) or a run without spaces.
fn tokens(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return found;
        }
        let quoted = rest.strip_prefix('"').and_then(|inner| inner.find('"')).map(|end| end + 2);
        let end = quoted.unwrap_or_else(|| rest.find(char::is_whitespace).unwrap_or(rest.len()));
        found.push(&rest[..end]);
        rest = &rest[end..];
    }
}

/// A typed number as a float; beyond what one holds, the largest one (infinity could not be saved).
fn to_float(number: &str) -> f32 {
    (number.parse::<f64>().unwrap_or_default() as f32).clamp(f32::MIN, f32::MAX)
}

/// The arguments typed as `text`.
pub fn parse_osc_args(text: &str) -> Vec<OscArg> {
    tokens(text)
        .into_iter()
        .map(|token| {
            if token.len() >= 2 && token.starts_with('"') && token.ends_with('"') {
                return OscArg::String(token[1..token.len() - 1].to_owned());
            }
            if is_int(token) {
                // Beyond what an int holds it is sent as a float.
                return match token.parse::<i32>() {
                    Ok(int) => OscArg::Int(int),
                    Err(_) => OscArg::Float(to_float(token)),
                };
            }
            if is_float(token) {
                return OscArg::Float(to_float(&token.replacen(',', ".", 1)));
            }
            OscArg::String(token.to_owned())
        })
        .collect()
}

/// A float that reads back as one: always with a decimal point.
fn float_text(value: f32) -> String {
    let text = value.to_string();
    if is_int(&text) { format!("{text}.0") } else { text }
}

/// The arguments as they are typed.
pub fn format_osc_args(args: &[OscArg]) -> String {
    args.iter()
        .map(|arg| match arg {
            OscArg::Int(int) => int.to_string(),
            OscArg::Float(float) => float_text(*float),
            OscArg::String(text) => {
                let plain = !text.is_empty()
                    && !text.contains(|character: char| character.is_whitespace() || character == '"')
                    && !is_int(text)
                    && !is_float(text);
                if plain { text.clone() } else { format!("\"{text}\"") }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_read_by_their_look() {
        assert_eq!(
            parse_osc_args(r#" 1 -2 1.0 0,5 .5 1e3 1.5e-2 go "two words" "3" "#),
            vec![
                OscArg::Int(1),
                OscArg::Int(-2),
                OscArg::Float(1.0),
                OscArg::Float(0.5),
                OscArg::Float(0.5),
                OscArg::String("1e3".into()),
                OscArg::Float(0.015),
                OscArg::String("go".into()),
                OscArg::String("two words".into()),
                OscArg::String("3".into()),
            ]
        );
        let huge = "9".repeat(50);
        assert_eq!(
            parse_osc_args(&format!("{huge} -{huge}.0")),
            vec![OscArg::Float(f32::MAX), OscArg::Float(f32::MIN)]
        );
        // An open quote is text up to the next space.
        assert_eq!(
            parse_osc_args(r#""open end"#),
            vec![OscArg::String("\"open".into()), OscArg::String("end".into())]
        );
        assert_eq!(parse_osc_args(""), vec![]);
    }

    #[test]
    fn arguments_read_back_as_they_were() {
        let args = vec![
            OscArg::Int(7),
            OscArg::Float(1.0),
            OscArg::Float(0.25),
            OscArg::String("go".into()),
            OscArg::String("two words".into()),
            OscArg::String("12".into()),
            OscArg::String(String::new()),
        ];
        let text = format_osc_args(&args);
        assert_eq!(text, r#"7 1.0 0.25 go "two words" "12" """#);
        assert_eq!(parse_osc_args(&text), args);
    }
}
