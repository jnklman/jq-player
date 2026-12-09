//! The wording of every notice kind and the key by which a newer notice replaces a shown one
//! (`app/src/lib/notices.ts`: `noticeText`, `noticeKey`). A notice is the JSON of `Notice::sent`.

use serde_json::Value;

use crate::errors::detail_text;
use crate::format::device_name;
use crate::i18n::t;
use crate::problems::{CueName, Timing, cue_name, timing_text};

/// A notice's fields, read as the texts the wording needs.
struct Fields<'a>(&'a Value);

impl Fields<'_> {
    /// A string, or a number as it is written.
    fn get(&self, name: &str) -> String {
        match self.0.get(name) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    }

    fn count(&self) -> u64 {
        self.0.get("count").and_then(Value::as_u64).unwrap_or_default()
    }

    /// A cue's name (`cueName`).
    fn cue(&self, name: &str) -> String {
        let cue = self.0.get(name).unwrap_or(&Value::Null);
        let field = |key: &str| cue.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        cue_name(&CueName { number: field("number"), title: field("title") })
    }

    /// What `errorText` makes of a `Detail`.
    fn error(&self, name: &str) -> String {
        self.0.get(name).map(detail_text).unwrap_or_default()
    }

    /// The `item` of a notice about a playlist item: `None` for the cue itself.
    fn item(&self) -> Option<String> {
        self.0.get("item").filter(|item| !item.is_null()).map(|_| self.get("item"))
    }

    fn device(&self) -> String {
        match self.0.get("device").and_then(Value::as_str) {
            Some("main") => t!("notice.device.main"),
            _ => t!("notice.device.preview"),
        }
    }

    fn timing(&self) -> String {
        let issue = self.0.get("issue").cloned().unwrap_or_default();
        serde_json::from_value::<Timing>(issue).ok().and_then(|issue| timing_text(&issue)).unwrap_or_default()
    }
}

/// The text of a notice, in the current language.
pub fn notice_text(notice: &Value) -> String {
    let n = Fields(notice);
    let kind = notice.get("kind").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "already_fading" => t!("notice.already_fading", cue = n.cue("cue")),
        "underrun" => t!("notice.underrun", file = n.get("file"), ms = n.get("ms")),
        "too_many_stretchers" => t!("notice.too_many_stretchers", cue = n.cue("cue")),
        "too_many_voices" => t!("notice.too_many_voices"),
        "already_running" => t!("notice.already_running", cue = n.cue("cue")),
        "placeholder" => t!("notice.placeholder", cue = n.cue("cue")),
        "no_stopwatch_chosen" => t!("notice.no_stopwatch_chosen", cue = n.cue("cue")),
        "stopwatch_missing" => t!("notice.stopwatch_missing", cue = n.cue("cue")),
        "cue_failed" => match n.item() {
            None => t!("notice.cue_failed", cue = n.cue("cue"), error = n.error("error")),
            Some(item) => t!("notice.item_failed", cue = n.cue("cue"), item = item, error = n.error("error")),
        },
        "no_target" => t!("notice.no_target", cue = n.cue("cue")),
        "target_in_group" => t!("notice.target_in_group", cue = n.cue("cue"), target = n.cue("target")),
        "target_missing" => t!("notice.target_missing", cue = n.cue("cue")),
        "goto_loop" => t!("notice.goto_loop", cue = n.cue("cue")),
        "start_loop" => t!("notice.start_loop", cue = n.cue("cue")),
        "not_preloaded" => t!("notice.not_preloaded", cue = n.cue("cue")),
        "fading_no_effect" => {
            let what = if n.get("ignores") == "reset" {
                t!("notice.ignores.reset")
            } else {
                t!("notice.ignores.fade_to_level")
            };
            t!("notice.fading_no_effect", cue = n.cue("cue"), what = what)
        }
        "mark_missing" => t!("notice.mark_missing", cue = n.cue("cue")),
        "preview_placeholder" => t!("notice.preview_placeholder"),
        "no_preview_output" => t!("notice.no_preview_output"),
        "preview_not_loadable" => t!("notice.preview_not_loadable", error = n.error("error")),
        "preview_failed" => t!("notice.preview_failed", error = n.error("error")),
        "engine_failed" => t!("notice.engine_failed", error = n.error("error")),
        "watcher_unavailable" => t!("notice.watcher_unavailable", error = n.error("error")),
        "audio_unavailable" => t!("notice.audio_unavailable", error = n.error("error")),
        "preview_unavailable" => t!("notice.preview_unavailable", error = n.error("error")),
        "stream_error" if n.get("device") == "main" => {
            t!("notice.stream_error.main", error = n.error("error"))
        }
        "stream_error" => t!("notice.stream_error.preview", error = n.error("error")),
        "device_lost" => t!(
            "notice.device_lost",
            device = n.device(),
            name = device_name(&n.get("name")),
            reason = n.error("reason")
        ),
        "device_back" => t!("notice.device_back", device = n.device(), name = device_name(&n.get("name"))),
        "device_switched" => {
            t!("notice.device_switched", device = n.device(), name = device_name(&n.get("name")))
        }
        "output_channels" => {
            let output = match n.0.get("output").and_then(Value::as_str) {
                Some(output) => output.to_owned(),
                None => t!("notice.preview"),
            };
            t!(
                "notice.output_channels",
                output = output,
                first = n.get("first"),
                second = n.get("second"),
                channels = n.get("channels")
            )
        }
        "keep_awake_failed" => t!("notice.keep_awake_failed", error = n.error("error")),
        "osc_listen_failed" => t!("notice.osc_listen_failed", port = n.get("port"), error = n.error("error")),
        "osc_send_unavailable" => t!("notice.osc_send_unavailable", error = n.error("error")),
        "midi_in_failed" | "midi_out_failed" | "msc_failed" | "learn_failed" | "import_failed" => {
            n.error("error")
        }
        "settings_not_saved" => t!("notice.settings_not_saved", error = n.error("error")),
        "autosave_failed" => t!("notice.autosave_failed", error = n.error("error")),
        "writes_pending" => t!("notice.writes_pending"),
        "settings_ignored" => t!("notice.settings_ignored", error = n.error("error")),
        "link_synced" => t!("notice.link_synced", cue = n.cue("cue")),
        "library_device_added" => {
            t!("notice.library_device_added", name = n.get("name"), port = n.get("port"))
        }
        "autosave_unreadable" => t!("notice.autosave_unreadable", error = n.error("error")),
        "autosave_not_deleted" => t!("notice.autosave_not_deleted", error = n.error("error")),
        "file_missing" => t!("notice.file_missing", file = n.get("file")),
        "case_mismatch" => t!("notice.case_mismatch", file = n.get("file"), actual = n.get("actual")),
        "changed_while_playing" => t!("notice.changed_while_playing", cue = n.cue("cue")),
        "file_now_missing" => t!("notice.file_now_missing", file = n.get("file")),
        "file_back" => t!("notice.file_back", file = n.get("file")),
        "file_changed" => t!("notice.file_changed", file = n.get("file")),
        "timing" => match n.item() {
            None => t!("notice.timing", cue = n.cue("cue"), issue = n.timing()),
            Some(item) => t!("notice.timing_item", cue = n.cue("cue"), item = item, issue = n.timing()),
        },
        "lock_failed" => {
            t!("notice.lock_failed", count = n.count(), file = n.get("file"), error = n.error("error"))
        }
        "not_copied" => t!("notice.not_copied", file = n.get("file"), error = n.error("error")),
        "search_aborted" => t!("notice.search_aborted"),
        "relinked_some" => {
            t!("notice.relinked_some", relinked = n.get("relinked"), missing = n.get("missing"))
        }
        "normalize_waiting" => t!("notice.normalize_waiting", count = n.count()),
        "outside_show_folder" => t!("notice.outside_show_folder", path = n.get("path")),
        "name_taken" => t!("notice.name_taken", name = n.get("name"), stored = n.get("stored")),
        "save_as_missing" => t!("notice.save_as_missing", count = n.count(), file = n.get("file")),
        "save_as_outside" => t!("notice.save_as_outside", count = n.count(), file = n.get("file")),
        "startup_open_failed" => {
            t!("notice.startup_open_failed", path = n.get("path"), error = n.error("error"))
        }
        "writer_panicked" => t!("notice.writer_panicked"),
        "internal_error" => t!("notice.internal_error"),
        "remote_stopped" => t!("notice.remote_stopped", error = n.error("error")),
        "remote_listen_failed" => {
            t!("notice.remote_listen_failed", port = n.get("port"), error = n.error("error"))
        }
        "remote_clients_not_saved" => t!("notice.remote_clients_not_saved", error = n.error("error")),
        "remote_join_request" => t!("notice.remote_join_request", name = n.get("name")),
        // A kind of a newer backend: better its name than nothing.
        other => other.to_owned(),
    }
}

/// Notices with the same key replace each other: the newer one says what is true now. Kinds about one thing that
/// changes (a device, a file, a count) share a key for that thing; any other notice is replaced only by the same one
/// again, so a repeated warning does not pile up.
pub fn notice_key(notice: &Value) -> String {
    let n = Fields(notice);
    let kind = notice.get("kind").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "underrun" => format!("underrun:{}", n.get("file")),
        "stream_error" => format!("stream_error:{}", n.get("device")),
        "device_lost" | "device_back" | "device_switched" => format!("device:{}", n.get("device")),
        "file_missing" | "file_now_missing" | "file_back" | "file_changed" => {
            format!("file:{}", n.get("file"))
        }
        "output_channels" => format!("output_channels:{}", n.get("output")),
        "audio_unavailable"
        | "preview_unavailable"
        | "engine_failed"
        | "preview_failed"
        | "keep_awake_failed"
        | "osc_listen_failed"
        | "osc_send_unavailable"
        | "midi_in_failed"
        | "midi_out_failed"
        | "settings_ignored"
        | "settings_not_saved"
        | "autosave_failed"
        | "lock_failed"
        | "relinked_some"
        | "normalize_waiting"
        | "writes_pending"
        | "remote_clients_not_saved" => kind.to_owned(),
        // Whether the web remote runs: the newer state replaces the older.
        "remote_stopped" | "remote_listen_failed" => "remote_server".to_owned(),
        _ => notice.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;
    use serde_json::json;

    use super::*;
    use crate::i18n::translate_in;

    fn cue() -> Value {
        json!({ "number": "12", "title": "Rain" })
    }

    #[test]
    fn kinds_are_worded_with_their_data() {
        let en = |key: &str, args: &[(&str, &dyn std::fmt::Display)]| translate_in(Lang::En, key, args);
        let text = notice_text(&json!({ "kind": "already_running", "cue": cue() }));
        assert!(text.contains("12"), "{text}");
        assert!(text.contains("Rain"), "{text}");
        assert_eq!(
            notice_text(&json!({ "kind": "file_missing", "file": "a.wav" })),
            en("notice.file_missing", &[("file", &"a.wav")])
        );
        assert!(notice_text(&json!({ "kind": "underrun", "file": "a.wav", "ms": 40 })).contains("40"));
        let item = notice_text(&json!({ "kind": "cue_failed", "cue": cue(), "item": 7, "error": "boom" }));
        assert!(item.contains("boom") && item.contains('7'), "{item}");
        let cue_only =
            notice_text(&json!({ "kind": "cue_failed", "cue": cue(), "item": null, "error": "boom" }));
        assert!(!cue_only.contains('7'), "{cue_only}");
        let lost =
            notice_text(&json!({ "kind": "device_lost", "device": "main", "name": "USB", "reason": "gone" }));
        assert!(lost.contains("USB") && lost.contains("gone"), "{lost}");
        assert_eq!(notice_text(&json!({ "kind": "midi_in_failed", "error": "no port" })), "no port");
        assert_eq!(notice_text(&json!({ "kind": "from_the_future" })), "from_the_future");
    }

    #[test]
    fn counts_choose_the_plural_form() {
        let one = notice_text(&json!({ "kind": "normalize_waiting", "count": 1 }));
        let many = notice_text(&json!({ "kind": "normalize_waiting", "count": 3 }));
        assert_ne!(one, many);
        assert!(many.contains('3'));
    }

    #[test]
    fn timing_issues_are_worded() {
        let text = notice_text(
            &json!({ "kind": "timing", "cue": cue(), "item": null, "issue": { "kind": "start_past_end" } }),
        );
        assert!(text.contains(&t!("timing.start_past_end")), "{text}");
    }

    #[test]
    fn keys_group_what_changes_and_keep_the_rest_apart() {
        let file = |kind: &str| notice_key(&json!({ "kind": kind, "file": "a.wav" }));
        assert_eq!(file("file_missing"), file("file_back"));
        assert_ne!(file("file_missing"), notice_key(&json!({ "kind": "file_missing", "file": "b.wav" })));
        let device = |kind: &str, which: &str| notice_key(&json!({ "kind": kind, "device": which }));
        assert_eq!(device("device_lost", "main"), device("device_back", "main"));
        assert_ne!(device("device_lost", "main"), device("device_lost", "preview"));
        assert_eq!(
            notice_key(&json!({ "kind": "remote_stopped" })),
            notice_key(&json!({ "kind": "remote_listen_failed", "port": 1 }))
        );
        let same = json!({ "kind": "already_running", "cue": cue() });
        assert_eq!(notice_key(&same), notice_key(&same.clone()));
    }
}
