//! What the backend says went wrong (a `Detail`: a text, or a kind with data), worded like `app/src/lib/errors.ts`.
//! Until that module is ported, a kind is worded by the generic rule most of its cases follow: the text
//! `error.<kind>` with the kind's fields as arguments (a nested detail worded the same way). A text is shown as it is.

use serde_json::Value;

use crate::i18n::translate;

/// The text of `detail` in the current language.
pub fn detail_text(detail: &Value) -> String {
    match detail {
        Value::String(text) => text.clone(),
        Value::Object(fields) => {
            let Some(kind) = fields.get("kind").and_then(Value::as_str) else {
                return detail.to_string();
            };
            let args: Vec<(&str, String)> = fields
                .iter()
                .filter(|(name, _)| *name != "kind")
                .map(|(name, value)| {
                    let text = match value {
                        Value::String(text) => text.clone(),
                        Value::Object(_) => detail_text(value),
                        other => other.to_string(),
                    };
                    (name.as_str(), text)
                })
                .collect();
            let args: Vec<(&str, &dyn std::fmt::Display)> =
                args.iter().map(|(name, text)| (*name, text as &dyn std::fmt::Display)).collect();
            translate(&format!("error.{kind}"), &args)
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;
    use serde_json::json;

    use super::*;
    use crate::i18n::translate_in;

    #[test]
    fn texts_stay_and_kinds_are_worded() {
        assert_eq!(detail_text(&json!("No such device")), "No such device");
        let lost = json!({ "kind": "audio_lost_recovering", "reason": { "kind": "audio_device_gone" } });
        let gone = translate("error.audio_device_gone", &[]);
        assert!(detail_text(&lost).contains(&gone), "{}", detail_text(&lost));
        let missing = json!({ "kind": "audio_device_not_found", "name": "USB" });
        assert!(detail_text(&missing).contains("USB"));
        assert_ne!(
            translate_in(Lang::En, "error.audio_device_not_found", &[]),
            "error.audio_device_not_found"
        );
    }
}
