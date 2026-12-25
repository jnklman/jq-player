//! Placeholders in a preset's texts and cue: `{p}` (the parameter's value,
//! after its map), `{p:02}` (zero padded to two digits), `{p+1}`/`{p-1}`,
//! `{p:label}` (a choice's label) and `{p:raw}` (the value before the map);
//! names are letters, digits and `_`. `{{` and `}}` are literal braces. A JSON string that is exactly one placeholder
//! without a format becomes a number where the value is one.

use std::collections::BTreeMap;

use jq_show::ParamValue;
use serde::Serialize;
use serde_json::Value;

/// A parameter's value as the placeholders use it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Filled {
    /// As entered.
    pub raw: ParamValue,
    /// After the parameter's map.
    pub mapped: ParamValue,
    /// A choice's label in the language of the insert.
    pub label: Option<String>,
}

pub(crate) type Values = BTreeMap<String, Filled>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TemplateError {
    /// A `{` without its `}`, or a format that does not exist.
    Syntax {
        text: String,
    },
    UnknownParam {
        param: String,
    },
    /// `:label` on a parameter that is not a choice.
    NoLabel {
        param: String,
    },
    /// `+`/`-` or zero padding on a text.
    NotANumber {
        param: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Spec {
    Plain,
    Pad(u8),
    Label,
    Raw,
}

#[derive(Clone, Debug, PartialEq)]
struct Placeholder {
    name: String,
    offset: i64,
    spec: Spec,
}

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    Value(Placeholder),
}

fn parse(text: &str) -> Result<Vec<Piece>, TemplateError> {
    let syntax = || TemplateError::Syntax { text: text.to_string() };
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                literal.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                literal.push('}');
            }
            '{' => {
                let mut inner = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(character) => inner.push(character),
                        None => return Err(syntax()),
                    }
                }
                if !literal.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut literal)));
                }
                pieces.push(Piece::Value(placeholder(&inner).ok_or_else(syntax)?));
            }
            '}' => return Err(syntax()),
            character => literal.push(character),
        }
    }
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}

/// Whether placeholders can name a parameter with this id: letters, digits and `_`.
pub fn is_param_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn placeholder(inner: &str) -> Option<Placeholder> {
    let (head, spec) = match inner.split_once(':') {
        None => (inner, Spec::Plain),
        Some((head, "label")) => (head, Spec::Label),
        Some((head, "raw")) => (head, Spec::Raw),
        Some((head, pad))
            if pad.len() >= 2 && pad.starts_with('0') && pad.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (head, Spec::Pad(pad[1..].parse().ok()?))
        }
        Some(_) => return None,
    };
    let (name, offset) = match head.find(['+', '-']) {
        None => (head, 0),
        Some(at) => {
            let amount: i64 = head[at + 1..].parse().ok()?;
            (&head[..at], if head.as_bytes()[at] == b'-' { amount.checked_neg()? } else { amount })
        }
    };
    is_param_id(name).then(|| Placeholder { name: name.to_string(), offset, spec })
}

/// Names of the parameters `text` uses.
pub(crate) fn names(text: &str) -> Result<Vec<String>, TemplateError> {
    Ok(parse(text)?
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Value(placeholder) => Some(placeholder.name),
            Piece::Text(_) => None,
        })
        .collect())
}

/// Names of the parameters used anywhere in `value`'s strings.
pub(crate) fn names_in(value: &Value) -> Result<Vec<String>, TemplateError> {
    let mut found = Vec::new();
    walk_strings(value, &mut |text| {
        found.extend(names(text)?);
        Ok(())
    })?;
    Ok(found)
}

fn walk_strings(
    value: &Value,
    visit: &mut impl FnMut(&str) -> Result<(), TemplateError>,
) -> Result<(), TemplateError> {
    match value {
        Value::String(text) => visit(text),
        Value::Array(items) => items.iter().try_for_each(|item| walk_strings(item, visit)),
        Value::Object(map) => map.values().try_for_each(|item| walk_strings(item, visit)),
        _ => Ok(()),
    }
}

/// A number as text: whole numbers without a fraction, others with at most
/// six decimals.
pub(crate) fn number_text(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        let text = format!("{number:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// A number as JSON: whole numbers as integers (so they read as `i32`/`u8`).
fn number_json(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        Value::from(number as i64)
    } else {
        Value::from(number)
    }
}

fn resolve(placeholder: &Placeholder, values: &Values) -> Result<ParamValue, TemplateError> {
    let filled = values
        .get(&placeholder.name)
        .ok_or_else(|| TemplateError::UnknownParam { param: placeholder.name.clone() })?;
    let value = match placeholder.spec {
        Spec::Label => {
            let label = filled
                .label
                .clone()
                .ok_or_else(|| TemplateError::NoLabel { param: placeholder.name.clone() })?;
            return Ok(ParamValue::Text(label));
        }
        Spec::Raw => &filled.raw,
        Spec::Plain | Spec::Pad(_) => &filled.mapped,
    };
    match (value, placeholder.offset, &placeholder.spec) {
        (ParamValue::Number(number), offset, _) => Ok(ParamValue::Number(number + offset as f64)),
        (ParamValue::Text(_), 0, Spec::Plain | Spec::Raw) => Ok(value.clone()),
        (ParamValue::Text(_), _, _) => Err(TemplateError::NotANumber { param: placeholder.name.clone() }),
    }
}

fn piece_text(placeholder: &Placeholder, values: &Values) -> Result<String, TemplateError> {
    Ok(match (resolve(placeholder, values)?, &placeholder.spec) {
        (ParamValue::Number(number), &Spec::Pad(width)) => {
            let (whole, width) = (number.round() as i64, width as usize);
            let digits = format!("{:0width$}", whole.unsigned_abs());
            if whole < 0 { format!("-{digits}") } else { digits }
        }
        (ParamValue::Number(number), _) => number_text(number),
        (ParamValue::Text(text), _) => text,
    })
}

/// `text` with its placeholders filled in.
pub(crate) fn fill_text(text: &str, values: &Values) -> Result<String, TemplateError> {
    parse(text)?
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => Ok(text.clone()),
            Piece::Value(placeholder) => piece_text(placeholder, values),
        })
        .collect()
}

/// A title with its placeholders filled in, runs of spaces left by empty
/// values collapsed.
pub(crate) fn fill_title(text: &str, values: &Values) -> Result<String, TemplateError> {
    Ok(fill_text(text, values)?.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// `value` with the placeholders in its strings filled in.
pub(crate) fn fill(value: &Value, values: &Values) -> Result<Value, TemplateError> {
    Ok(match value {
        Value::String(text) => {
            let pieces = parse(text)?;
            match pieces.as_slice() {
                [Piece::Value(placeholder)] if matches!(placeholder.spec, Spec::Plain | Spec::Raw) => {
                    match resolve(placeholder, values)? {
                        ParamValue::Number(number) => number_json(number),
                        ParamValue::Text(text) => Value::String(text),
                    }
                }
                _ => Value::String(fill_text(text, values)?),
            }
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| fill(item, values)).collect::<Result<_, _>>()?)
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| Ok((key.clone(), fill(item, values)?)))
                .collect::<Result<_, TemplateError>>()?,
        ),
        other => other.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> Values {
        let num = |raw: f64, mapped: f64| Filled {
            raw: ParamValue::Number(raw),
            mapped: ParamValue::Number(mapped),
            label: None,
        };
        BTreeMap::from([
            ("ch".into(), num(5.0, 5.0)),
            ("level".into(), num(0.0, 0.75)),
            (
                "state".into(),
                Filled {
                    raw: ParamValue::Number(0.0),
                    mapped: ParamValue::Number(0.0),
                    label: Some("Mute".into()),
                },
            ),
            (
                "name".into(),
                Filled {
                    raw: ParamValue::Text("Vox".into()),
                    mapped: ParamValue::Text("Vox".into()),
                    label: None,
                },
            ),
            (
                "cue".into(),
                Filled {
                    raw: ParamValue::Text(String::new()),
                    mapped: ParamValue::Text(String::new()),
                    label: None,
                },
            ),
        ])
    }

    #[test]
    fn fills_texts() {
        let filled = values();
        assert_eq!(fill_text("/ch/{ch:02}/mix/on", &filled).unwrap(), "/ch/05/mix/on");
        assert_eq!(fill_text("{ch+1}|{ch-1}|{ch:03}", &filled).unwrap(), "6|4|005");
        assert_eq!(fill_text("Ch {ch}: {state:label}", &filled).unwrap(), "Ch 5: Mute");
        assert_eq!(fill_text("{level} / {level:raw} dB", &filled).unwrap(), "0.75 / 0 dB");
        assert_eq!(fill_text("{{literal}} {name}", &filled).unwrap(), "{literal} Vox");
        assert_eq!(fill_title("MSC GO {cue}", &filled).unwrap(), "MSC GO");
    }

    #[test]
    fn whole_placeholders_keep_their_type() {
        let filled = values();
        let template = serde_json::json!({ "a": "{ch}", "b": "{level}", "c": "{name}", "d": "{ch:02}", "e": ["{state}"] });
        let filled = fill(&template, &filled).unwrap();
        assert_eq!(filled, serde_json::json!({ "a": 5, "b": 0.75, "c": "Vox", "d": "05", "e": [0] }));
        assert!(filled["a"].is_i64());
    }

    #[test]
    fn rejects_bad_placeholders() {
        let filled = values();
        assert!(matches!(fill_text("{ch", &filled), Err(TemplateError::Syntax { .. })));
        assert!(matches!(fill_text("a}b", &filled), Err(TemplateError::Syntax { .. })));
        assert!(matches!(fill_text("{ch:x}", &filled), Err(TemplateError::Syntax { .. })));
        assert!(matches!(fill_text("{nope}", &filled), Err(TemplateError::UnknownParam { .. })));
        assert!(matches!(fill_text("{ch:label}", &filled), Err(TemplateError::NoLabel { .. })));
        assert!(matches!(fill_text("{name+1}", &filled), Err(TemplateError::NotANumber { .. })));
        // Numbers no text is made with.
        for text in ["{ch:099999}", "{ch--9223372036854775808}", "{ch+9223372036854775808}"] {
            assert!(matches!(fill_text(text, &filled), Err(TemplateError::Syntax { .. })), "{text}");
        }
        assert_eq!(names("/x/{ch:02}/{state:label}").unwrap(), vec!["ch", "state"]);
    }

    #[test]
    fn pads_negative_and_huge_numbers() {
        let filled = |number: f64| {
            let value = ParamValue::Number(number);
            BTreeMap::from([("n".into(), Filled { raw: value.clone(), mapped: value, label: None })])
        };
        assert_eq!(fill_text("{n:02}", &filled(-5.0)).unwrap(), "-05");
        assert_eq!(fill_text("{n:02}", &filled(-0.4)).unwrap(), "00");
        assert_eq!(fill_text("{n:02}", &filled(-1e300)).unwrap(), "-9223372036854775808");
    }

    #[test]
    fn writes_numbers_plainly() {
        assert_eq!(number_text(3.0), "3");
        assert_eq!(number_text(-10.5), "-10.5");
        assert_eq!(number_text(0.1 + 0.2), "0.3");
    }
}
