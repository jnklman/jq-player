//! What the backend says went wrong, worded exactly as `app/src/lib/errors.ts` does: a command's rejection
//! (`CommandError`) or a `Detail` of a layer below (a text of a system, shown as it is, or a message of a kind with
//! its data). Both arrive as JSON (`{ "kind": …, …data }` or a string). A kind this UI does not know yet (a newer
//! backend) shows as its JSON, which says the most.

use std::fmt::Display;

use jq_show::Chord;
use serde_json::Value;

use crate::format::device_name;
use crate::i18n::{t, translate};
use crate::keys::key_text;
use crate::problems::{CueName, cue_name};

/// Kinds worded by the text `error.<kind>` without data.
const PLAIN: &[&str] = &[
    "no_show",
    "no_reply",
    "backend_locked",
    "thread_ended",
    "no_library_folder",
    "library_not_found",
    "preset_not_found",
    "library_built_in",
    "not_from_preset",
    "library_not_own",
    "show_mode_locked",
    "media_dir_busy_cue",
    "media_dir_busy_files",
    "decide_recovery",
    "media_dir_has_show",
    "name_empty",
    "save_as_busy_cue",
    "save_as_busy_files",
    "save_as_changed",
    "convert_control_only",
    "stopwatch_name",
    "playlist_not_found",
    "item_not_found",
    "sound_not_found",
    "file_unused",
    "search_running",
    "invalid_file_name",
    "no_group_in_group",
    "group_not_found",
    "output_name",
    "main_output",
    "level_gap",
    "next_item_playlist_only",
    "scene_main_only",
    "goto_top_level",
    "others_duck",
    "hotkey_main_only",
    "midi_main_only",
    "no_midi_input",
    "jump_times",
    "msc_device",
    "osc_port",
    "remote_port",
    "channels_from_one",
    "min_channels",
    "settings_show_mode_locked",
    "audio_device_busy",
    "remote_not_allowed",
    "remote_crashed",
    "remote_too_many_requests",
    "remote_name_missing",
    "remote_bad_role",
    "remote_unknown_client",
    "remote_preview_busy",
    "remote_preview_slow",
    "preview_not_sound",
    "update_busy",
    "update_locked",
    "update_installing",
    "update_unsaved",
    "update_none_pending",
    "update_writes_pending",
    "update_portable",
    "update_rpm",
    "update_not_bundled",
    "update_no_download",
    "update_bad_signature",
    "update_wrong_format",
    "update_package_failed",
    "update_too_large",
    "cue_not_found",
    "link_needs_two",
    "link_not_groups",
    "link_same_type",
    "nothing_selected",
    "group_main_only",
    "group_not_scenes",
    "group_not_nested",
    "audio_no_default_device",
    "audio_stopped",
    "audio_channels",
    "audio_device_gone",
    "audio_stream_invalidated",
    "audio_host_lost",
    "audio_default_changed",
    "audio_no_data",
    "engine_queue_full",
    "media_no_audio_track",
    "media_midi",
    "media_cancelled",
    "media_unsupported",
    "media_corrupt",
    "media_seek_failed",
    "media_too_large",
    "media_decode_error",
    "copy_no_file_name",
    "copy_cancelled",
    "outside_media",
    "runner_still_copying",
    "runner_no_osc_device",
    "runner_osc_unavailable",
    "runner_no_midi_output",
    "panels_locked",
    "keylabels_no_display",
    "keylabels_no_layout",
    "keylabels_unavailable",
];

/// Kinds worded by the text `error.<kind>` with some of their fields, under their own names.
const WITH_FIELDS: &[(&str, &[&str])] = &[
    ("peak_cache_not_cleared", &["error"]),
    ("media_dir_not_found", &["path"]),
    ("file_manager_failed", &["error"]),
    ("library_io", &["path", "error"]),
    ("media_dir_unreachable", &["error"]),
    ("not_a_folder", &["path"]),
    ("show_dir_unreachable", &["error"]),
    ("media_dir_not_storable", &["path"]),
    ("countdown_range", &["name"]),
    ("stopwatch_id", &["id"]),
    ("device_id", &["id"]),
    ("device_address", &["name"]),
    ("loudness_range", &["min", "max"]),
    ("output_id", &["id"]),
    ("level_limits", &["min", "max"]),
    ("others_fade", &["max"]),
    ("keep_alive_level", &["min", "max"]),
    ("buffer_size", &["min", "max"]),
    ("remote_bad_call", &["error"]),
    ("file_invalid", &["path", "error"]),
    ("file_wrong_format", &["path", "found"]),
    ("file_too_new", &["path", "found", "current"]),
    ("invalid_name", &["name"]),
    ("exists", &["path"]),
    ("audio_host_unavailable", &["name", "available"]),
    ("audio_device_not_found", &["name"]),
    ("audio_unsupported_format", &["format"]),
    ("audio_cpal", &["error"]),
    ("audio_xruns", &["count"]),
    ("engine_sample_rate_mismatch", &["buffer", "engine"]),
    ("engine_output_channel", &["first", "second", "channels"]),
    ("media_unsupported_codec", &["codec"]),
    ("media_resample_failed", &["message"]),
    ("media_read_error", &["error"]),
    ("midi_unavailable", &["error"]),
    ("midi_no_input", &["name"]),
    ("midi_input_error", &["name", "error"]),
    ("midi_no_output", &["name"]),
    ("midi_output_error", &["name", "error"]),
    ("midi_msc_no_cue", &["number"]),
    ("midi_bad_channel", &["channel"]),
    ("midi_msc_cue_digits", &["text"]),
    ("osc_sender_stopped", &["target"]),
    ("osc_address_not_found", &["target"]),
    ("osc_address_slash", &["address"]),
    ("osc_encode_failed", &["error"]),
    ("runner_osc_device_missing", &["device"]),
    ("runner_osc_no_address", &["device"]),
];

/// An error's fields, read as the texts the wording needs.
struct Fields<'a>(&'a Value);

impl Fields<'_> {
    fn value(&self, name: &str) -> &Value {
        self.0.get(name).unwrap_or(&Value::Null)
    }

    /// A string as it is, a number as JavaScript writes it (`3`, not `3.0`).
    fn text(&self, name: &str) -> String {
        plain(self.value(name))
    }

    /// `errorText` of a nested detail.
    fn nested(&self, name: &str) -> String {
        detail_text(self.value(name))
    }

    /// `keyText` of a chord.
    fn key(&self, name: &str) -> String {
        serde_json::from_value::<Chord>(self.value(name).clone())
            .map(|chord| key_text(&chord))
            .unwrap_or_default()
    }

    /// `actionName`: the global action's name, else the action itself.
    fn action(&self, name: &str) -> String {
        let action = self.text(name);
        let key = format!("action.{action}");
        let text = translate(&key, &[]);
        if text == key { action } else { text }
    }

    /// `cueName`.
    fn cue(&self, name: &str) -> String {
        cue_name(&serde_json::from_value::<CueName>(self.value(name).clone()).unwrap_or_default())
    }
}

/// A JSON value as JavaScript prints it in a template, a fraction in the current language's decimal sign.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Number(number) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 1e15 => format!("{float:.0}"),
            Some(float) => crate::format::number(float, None),
            None => number.to_string(),
        },
        other => other.to_string(),
    }
}

/// `errorText`: what went wrong, in the current language. A string is a system's text and stays as it is.
pub fn detail_text(detail: &Value) -> String {
    match detail {
        Value::String(text) => text.clone(),
        Value::Object(fields) if fields.get("kind").is_some_and(Value::is_string) => {
            command_error_text(detail)
        }
        other => other.to_string(),
    }
}

fn command_error_text(error: &Value) -> String {
    let e = Fields(error);
    let kind = e.text("kind");
    let kind = kind.as_str();
    let with = |key: &str, args: &[(&str, &dyn Display)]| translate(key, args);
    if PLAIN.contains(&kind) {
        return translate(&format!("error.{kind}"), &[]);
    }
    if let Some((_, names)) = WITH_FIELDS.iter().find(|(known, _)| *known == kind) {
        let values: Vec<(&str, String)> = names.iter().map(|name| (*name, e.text(name))).collect();
        let args: Vec<(&str, &dyn Display)> =
            values.iter().map(|(name, text)| (*name, text as &dyn Display)).collect();
        return translate(&format!("error.{kind}"), &args);
    }
    match kind {
        "writer_panicked" => t!("notice.writer_panicked"),
        "preview_placeholder" => t!("notice.preview_placeholder"),
        "library_file" => {
            t!("error.library_file", path = e.text("path"), error = library_error_text(e.value("error")))
        }
        "preset" => library_error_text(e.value("error")),
        "media_not_copied" => t!("error.media_not_copied", error = e.nested("error")),
        "output_in_use" => t!("error.output_in_use", output = e.text("output"), cue = e.cue("cue")),
        "hotkey_fixed" | "key_fixed" => t!("error.key_fixed", key = e.key("key")),
        "hotkey_global" => t!("error.hotkey_global", key = e.key("key"), action = e.action("action")),
        "midi_global" => t!("error.midi_global", action = e.action("action")),
        "keyboard_only" => t!("error.keyboard_only", action = e.action("action")),
        "setting_negative" => t!("error.setting_negative", what = setting_name(&e.text("setting"))),
        "setting_positive" => t!("error.setting_positive", what = setting_name(&e.text("setting"))),
        "device_too_few_channels" => t!(
            "error.device_too_few_channels",
            name = device_name(&e.text("name")),
            max = e.text("max"),
            channels = e.text("channels")
        ),
        "pair_missing" => {
            let output = match e.value("output") {
                Value::String(output) => output.clone(),
                _ => t!("notice.preview"),
            };
            let key = if e.value("set").as_bool() == Some(true) {
                "error.pair_missing_set"
            } else {
                "error.pair_missing_has"
            };
            with(
                key,
                &[
                    ("output", &output),
                    ("first", &e.text("first")),
                    ("second", &e.text("second")),
                    ("name", &device_name(&e.text("name"))),
                    ("limit", &e.text("limit")),
                ],
            )
        }
        "remote_key_action" => t!("error.remote_key_action", action = e.action("action")),
        "key_missing" => t!("error.key_missing", action = e.action("action")),
        "key_taken" => t!("error.key_taken", key = e.key("key"), action = e.action("action")),
        "too_many_keys" => t!("error.too_many_keys", action = e.action("action"), max = e.text("max")),
        "file_io" => format!("{}: {}", e.text("path"), e.text("error")),
        "update_check_failed" => t!("error.update_check_failed", error = e.nested("error")),
        "update_install_failed" => t!("error.update_install_failed", error = e.nested("error")),
        "audio_lost_recovering" => t!("error.audio_lost_recovering", reason = e.nested("reason")),
        "audio_lost_last_attempt" => {
            t!("error.audio_lost_last_attempt", reason = e.nested("reason"), error = e.nested("error"))
        }
        "engine_invalid_region" => {
            let problem = translate(&format!("error.engine_region.{}", e.text("problem")), &[]);
            t!("error.engine_invalid_region", problem = problem)
        }
        "media_file" => t!("error.media_file", path = e.text("path"), reason = e.nested("reason")),
        "midi_out_of_range" => {
            let what = translate(&format!("midi.what.{}", e.text("what")), &[]);
            t!("error.midi_out_of_range", what = what, value = e.text("value"))
        }
        "runner_file_not_loadable" => t!("error.runner_file_not_loadable", error = e.nested("error")),
        "panels_not_opened" => {
            let panels: Vec<String> = e
                .value("panels")
                .as_array()
                .map(|panels| panels.iter().map(plain).collect())
                .unwrap_or_default();
            t!("error.panels_not_opened", panels = panels.join(", "))
        }
        // A kind this UI does not know yet: its data says the most.
        _ => error.to_string(),
    }
}

/// The name of a checked setting (`SETTINGS`).
fn setting_name(setting: &str) -> String {
    translate(&format!("error.setting.{setting}"), &[])
}

/// `libraryErrorText`: what is wrong with a library file or a preset's parameters.
pub fn library_error_text(error: &Value) -> String {
    let e = Fields(error);
    match e.text("kind").as_str() {
        "too_large" => {
            let megabytes =
                (error.get("max").and_then(Value::as_f64).unwrap_or_default() / (1024.0 * 1024.0)).round();
            t!("library_error.too_large", max = format!("{megabytes:.0}"))
        }
        "invalid" => t!("library_error.invalid", error = e.text("error")),
        "wrong_format" => {
            let found = e.text("found");
            t!("library_error.wrong_format", found = if found.is_empty() { "–".to_owned() } else { found })
        }
        "too_new" => t!("library_error.too_new", found = e.text("found"), current = e.text("current")),
        "duplicate" => t!("library_error.duplicate", id = e.text("id")),
        "unknown_category" => {
            t!("library_error.unknown_category", preset = e.text("preset"), category = e.text("category"))
        }
        "param" => t!(
            "library_error.param",
            preset = e.text("preset"),
            param = e.text("param"),
            problem = param_problem_text(e.value("problem"))
        ),
        "template" => {
            let template = Fields(e.value("error"));
            let problem = if template.text("kind") == "syntax" {
                template.text("text")
            } else {
                template.text("param")
            };
            t!("library_error.template", preset = e.text("preset"), problem = problem)
        }
        "cue" => cue_problem_text(&e.text("preset"), e.value("problem")),
        "preset_not_found" => t!("error.preset_not_found"),
        "no_name" => t!("library_error.no_name"),
        "no_title" => t!("library_error.no_title", preset = e.text("preset")),
        "draft" => t!("library_error.draft"),
        _ => error.to_string(),
    }
}

fn cue_problem_text(preset: &str, problem: &Value) -> String {
    let p = Fields(problem);
    match p.text("kind").as_str() {
        "invalid" => t!("library_error.cue_invalid", preset = preset, error = p.text("error")),
        "media" => t!("library_error.cue_media", preset = preset),
        "stopwatch" => t!("library_error.cue_stopwatch", preset = preset),
        "trigger" => t!("library_error.cue_trigger", preset = preset),
        "outside_target" => t!("library_error.cue_outside", preset = preset),
        "unknown_device" => t!("library_error.cue_device", preset = preset, device = p.text("device")),
        _ => problem.to_string(),
    }
}

fn param_problem_text(problem: &Value) -> String {
    let p = Fields(problem);
    match p.text("kind").as_str() {
        "range" => t!("library_error.problem.range"),
        "map" => t!("library_error.problem.map"),
        "pattern" => t!("library_error.problem.pattern"),
        "choices" => t!("library_error.problem.choices"),
        "wrong_type" => t!("library_error.problem.wrong_type"),
        "out_of_range" => t!("library.param.range", min = p.text("min"), max = p.text("max")),
        "required" => t!("library.param.required"),
        "too_long" => t!("library.param.too_long", max = p.text("max")),
        "no_match" => t!("library.param.pattern"),
        "not_a_choice" => t!("library.param.choice"),
        _ => problem.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;
    use serde_json::json;

    use super::*;
    use crate::i18n::translate_in;

    fn en(key: &str, args: &[(&str, &dyn Display)]) -> String {
        translate_in(Lang::En, key, args)
    }

    fn key() -> Value {
        json!({ "code": "F5", "label": "", "ctrl": false, "shift": false, "alt": false })
    }

    /// One error of every kind of `errors.test.ts`, with its data.
    fn every_error() -> Vec<Value> {
        let cue = json!({ "number": "1", "title": "Rain" });
        let error = "disk gone";
        let mut all: Vec<Value> = PLAIN.iter().map(|kind| json!({ "kind": kind })).collect();
        all.extend(WITH_FIELDS.iter().map(|(kind, names)| {
            let mut fields = serde_json::Map::from_iter([("kind".to_owned(), json!(kind))]);
            for name in *names {
                fields.insert((*name).to_owned(), json!(if *name == "error" { error } else { "7" }));
            }
            Value::Object(fields)
        }));
        all.extend([
            json!({ "kind": "writer_panicked" }),
            json!({ "kind": "preview_placeholder" }),
            json!({ "kind": "library_file", "path": "/d/x.jqlibrary", "error": { "kind": "too_new", "found": 2, "current": 1 } }),
            json!({ "kind": "preset", "error": { "kind": "param", "preset": "p", "param": "ch", "problem": { "kind": "out_of_range", "min": 1, "max": 32 } } }),
            json!({ "kind": "media_not_copied", "error": error }),
            json!({ "kind": "output_in_use", "output": "Monitor", "cue": cue }),
            json!({ "kind": "hotkey_fixed", "key": key() }),
            json!({ "kind": "key_fixed", "key": key() }),
            json!({ "kind": "hotkey_global", "key": key(), "action": "go" }),
            json!({ "kind": "midi_global", "action": "stop_all" }),
            json!({ "kind": "keyboard_only", "action": "preview" }),
            json!({ "kind": "setting_negative", "setting": "fade_all" }),
            json!({ "kind": "setting_positive", "setting": "rate_step" }),
            json!({ "kind": "device_too_few_channels", "name": "AG08", "max": 8, "channels": 10 }),
            json!({ "kind": "pair_missing", "output": null, "first": 9, "second": 10, "name": "AG08", "limit": 8, "set": false }),
            json!({ "kind": "remote_key_action", "action": "preview" }),
            json!({ "kind": "file_io", "path": "/a.jqshow", "error": error }),
            json!({ "kind": "key_missing", "action": "go" }),
            json!({ "kind": "key_taken", "key": key(), "action": "go" }),
            json!({ "kind": "too_many_keys", "action": "go", "max": 2 }),
            json!({ "kind": "audio_lost_recovering", "reason": { "kind": "audio_device_gone" } }),
            json!({ "kind": "audio_lost_last_attempt", "reason": { "kind": "audio_no_data" }, "error": { "kind": "audio_device_not_found", "name": "USB" } }),
            json!({ "kind": "engine_invalid_region", "problem": "loops_unordered" }),
            json!({ "kind": "media_file", "path": "/m/a.wav", "reason": { "kind": "media_corrupt" } }),
            json!({ "kind": "midi_out_of_range", "what": "velocity", "value": 200 }),
            json!({ "kind": "runner_file_not_loadable", "error": { "kind": "media_file", "path": "/m/a.wav", "reason": "gone" } }),
            json!({ "kind": "panels_not_opened", "panels": ["cues", "stopwatches"] }),
        ]);
        all
    }

    /// Every kind is worded in both languages with all its data filled in.
    #[test]
    fn every_error_is_worded_with_all_its_data() {
        for error in every_error() {
            let text = detail_text(&error);
            assert!(
                !text.is_empty() && !text.contains(['{', '}']) && text != error.to_string().as_str(),
                "{error}: {text:?}"
            );
        }
    }

    #[test]
    fn the_lists_cover_the_catalog() {
        // Every `error.<kind>` text of a plain kind exists.
        for kind in PLAIN {
            assert_ne!(
                translate_in(Lang::En, &format!("error.{kind}"), &[]),
                format!("error.{kind}"),
                "{kind}"
            );
        }
    }

    #[test]
    fn cues_keys_actions_numbers_and_settings_are_filled_in() {
        assert_eq!(
            detail_text(&json!({ "kind": "hotkey_global", "key": key(), "action": "go" })),
            "F5 is assigned globally to “GO”"
        );
        assert_eq!(
            detail_text(
                &json!({ "kind": "output_in_use", "output": "Monitor", "cue": { "number": "1", "title": "Rain" } })
            ),
            "Output “Monitor” is still used by cue 1 “Rain”"
        );
        assert_eq!(
            detail_text(&json!({ "kind": "setting_negative", "setting": "fade_all" })),
            "FADE ALL time must be a number ≥ 0"
        );
        assert_eq!(
            detail_text(
                &json!({ "kind": "pair_missing", "output": null, "first": 9, "second": 10, "name": "AG08", "limit": 8, "set": false })
            ),
            "Preview: channels 9/10 do not exist, “AG08” has 8 channels"
        );
        assert!(detail_text(&json!({ "kind": "pair_missing", "output": "A", "first": 1, "second": 2, "name": "X", "limit": 1, "set": true })).contains("is set to 1 channels"));
        // A whole number from Rust's f64 is written as JavaScript does.
        assert_eq!(plain(&json!(-40.0)), "-40");
        assert_eq!(plain(&json!(1.5)), "1.5");
        assert_eq!(
            detail_text(&json!({ "kind": "loudness_range", "min": -40.0, "max": -6.0 })),
            en("error.loudness_range", &[("min", &"-40"), ("max", &"-6")])
        );
    }

    #[test]
    fn nested_details_and_the_programs_own_devices() {
        assert_eq!(
            detail_text(
                &json!({ "kind": "media_file", "path": "/m/a.wav", "reason": { "kind": "media_unsupported" } })
            ),
            "/m/a.wav: not a supported audio format"
        );
        assert_eq!(
            detail_text(
                &json!({ "kind": "audio_lost_recovering", "reason": { "kind": "audio_device_gone" } })
            ),
            "Device no longer available; the audio engine is being recovered"
        );
        assert_eq!(
            detail_text(&json!({ "kind": "midi_out_of_range", "what": "velocity", "value": 200 })),
            "Velocity 200 is not in 0–127"
        );
        assert_eq!(
            detail_text(
                &json!({ "kind": "device_too_few_channels", "name": "@default", "max": 2, "channels": 4 })
            ),
            "“Default device” only has 2 channels, 4 are set"
        );
        assert_eq!(
            detail_text(&json!({ "kind": "panels_not_opened", "panels": ["a", "b"] })),
            en("error.panels_not_opened", &[("panels", &"a, b")])
        );
    }

    #[test]
    fn what_is_no_command_error_shows_as_it_is() {
        assert_eq!(detail_text(&json!("refused")), "refused");
        assert_eq!(
            detail_text(&json!({ "kind": "from_a_newer_backend", "x": 1 })),
            r#"{"kind":"from_a_newer_backend","x":1}"#
        );
        assert_eq!(detail_text(&json!(5)), "5");
    }

    #[test]
    fn library_errors() {
        let too_large = library_error_text(&json!({ "kind": "too_large", "max": 5 * 1024 * 1024 }));
        assert!(too_large.contains('5'), "{too_large}");
        let wrong = library_error_text(&json!({ "kind": "wrong_format", "found": "" }));
        assert!(wrong.contains('–'), "{wrong}");
        let template = library_error_text(
            &json!({ "kind": "template", "preset": "p", "error": { "kind": "syntax", "text": "bad {" } }),
        );
        assert!(template.contains("bad {"), "{template}");
        let cue = library_error_text(
            &json!({ "kind": "cue", "preset": "p", "problem": { "kind": "unknown_device", "device": "X32" } }),
        );
        assert!(cue.contains("X32"), "{cue}");
    }
}
