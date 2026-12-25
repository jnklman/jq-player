//! What the remote page and the server say to each other: JSON text frames
//! over the WebSocket (see `remote/src/socket.ts` for the other side).
//!
//! Server → client: `hello {instance, client, name, role, keys, preview, boards}`
//! once, `role {role}` when the host changes it, `options {keys, preview, boards}`
//! when the device's own keys, its right to preview or its arrangement of the
//! soundboard change, `event {name,
//! payload}` (`show`, `state`, `language_changed`, `preview_progress`),
//! `reply {id, ok | err}` and `ping` after two seconds without another frame.
//! Client → server: `call {id, cmd, args}`, and `holding` every second while
//! the page holds a soundboard button down (see `holds.rs`). Which commands a client may call
//! depends on its role and is checked here, not in the page.

use jq_core::Action;
use jq_core::error::{AppError, Error};
use jq_core::keys::{ControlAction, KeyBinding, check_keys};
use jq_show::{CueId, StopwatchAction};
use serde::{Deserialize, Serialize};

use super::boards::{self, BoardChange};
use super::clients::DeviceOptions;

/// What a device may do. Ordered: each role may do what the one before may.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Asked to join, not let in yet: sees nothing.
    Pending,
    /// Sees the show (cue list, running cues, stopwatches).
    View,
    /// Also operates it: GO, stops, playhead, stopwatches.
    Control,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Call {
        id: u64,
        cmd: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// The page still holds a button down.
    Holding,
}

/// A command a client may call, checked against its role.
#[derive(Debug, PartialEq)]
pub enum Call {
    GetShow,
    GetLanguage,
    Action(Action),
    Stopwatch(String, StopwatchAction),
    /// The device's own keys; `None` = the host's again.
    SetOwnKeys(Option<Vec<KeyBinding>>),
    /// A preview of the cue on the device itself (if the host lets it).
    LocalPreview(CueId),
    /// The device presses the soundboard button of a cue (`true`), or lets go of it: every press is followed by its
    /// end, whether or not the cue goes by that.
    HoldCue(CueId, bool),
    /// How the device has the soundboard's buttons.
    SetOwnBoard(BoardChange),
}

/// The global actions a device's keys may trigger: those of the whole show,
/// none on a selection, of the editor or of the host's preview (the page has
/// the same in `REMOTE_ACTIONS` in `remote/src/keys.ts`; a test compares them).
pub const REMOTE_ACTIONS: [ControlAction; 14] = [
    ControlAction::Go,
    ControlAction::StopAll,
    ControlAction::Panic,
    ControlAction::Oops,
    ControlAction::FadeAll,
    ControlAction::PauseAll,
    ControlAction::ResumeAll,
    ControlAction::TogglePauseAll,
    ControlAction::PlayheadNext,
    ControlAction::PlayheadPrev,
    ControlAction::SceneNext,
    ControlAction::ScenePrev,
    ControlAction::PlayheadToRunning,
    ControlAction::ResetShow,
];

/// Refuses keys for other actions than [`REMOTE_ACTIONS`], and what the
/// host's own keys may not be either (fixed keys, a key used twice …).
pub fn check_remote_keys(keys: &[KeyBinding]) -> Result<(), Error> {
    if let Some(other) = keys.iter().find(|b| !REMOTE_ACTIONS.contains(&b.action)) {
        return Err(AppError::RemoteKeyAction { action: other.action }.into());
    }
    Ok(check_keys(keys)?)
}

#[derive(Deserialize)]
struct ActionArgs {
    action: Action,
}

#[derive(Deserialize)]
struct StopwatchArgs {
    id: String,
    action: StopwatchAction,
}

#[derive(Deserialize)]
struct CueArgs {
    cue: CueId,
}

#[derive(Deserialize)]
struct HoldArgs {
    cue: CueId,
    held: bool,
}

#[derive(Deserialize)]
struct KeysArgs {
    keys: Option<Vec<KeyBinding>>,
}

/// The least role that may call `cmd`; `None` = no remote client may.
pub fn required_role(cmd: &str) -> Option<Role> {
    match cmd {
        "get_show" | "get_language" | "local_preview" => Some(Role::View),
        "action" | "stopwatch" | "set_own_keys" | "hold_cue" | "set_own_board" => Some(Role::Control),
        _ => None,
    }
}

/// Decodes the call `cmd` with `args` if `role` may make it.
pub fn decode(role: Role, cmd: &str, args: serde_json::Value) -> Result<Call, Error> {
    let allowed = required_role(cmd).is_some_and(|needed| role >= needed);
    if !allowed {
        return Err(AppError::RemoteNotAllowed.into());
    }
    let bad = |e: serde_json::Error| Error::from(AppError::RemoteBadCall { error: e.to_string() });
    Ok(match cmd {
        "get_show" => Call::GetShow,
        "get_language" => Call::GetLanguage,
        "action" => {
            let ActionArgs { action } = serde_json::from_value(args).map_err(bad)?;
            // The preview output is the host's headphones, not the show.
            if matches!(action, Action::Preview(_) | Action::StopPreview) {
                return Err(AppError::RemoteNotAllowed.into());
            }
            Call::Action(action)
        }
        "stopwatch" => {
            let StopwatchArgs { id, action } = serde_json::from_value(args).map_err(bad)?;
            Call::Stopwatch(id, action)
        }
        "set_own_keys" => {
            let KeysArgs { keys } = serde_json::from_value(args).map_err(bad)?;
            if let Some(keys) = &keys {
                check_remote_keys(keys)?;
            }
            Call::SetOwnKeys(keys)
        }
        "local_preview" => {
            let CueArgs { cue } = serde_json::from_value(args).map_err(bad)?;
            Call::LocalPreview(cue)
        }
        "hold_cue" => {
            let HoldArgs { cue, held } = serde_json::from_value(args).map_err(bad)?;
            Call::HoldCue(cue, held)
        }
        "set_own_board" => {
            let change = serde_json::from_value(args).map_err(bad)?;
            boards::check(&change)?;
            Call::SetOwnBoard(change)
        }
        _ => return Err(AppError::RemoteNotAllowed.into()),
    })
}

/// A text frame of a server message.
pub fn hello(instance: &str, client: &str, name: &str, role: Role, options: &DeviceOptions) -> String {
    serde_json::json!({
        "type": "hello", "instance": instance, "client": client, "name": name, "role": role,
        "keys": options.keys, "preview": options.preview, "boards": options.boards,
    })
    .to_string()
}

/// The device's own keys (`null`: it uses the host's), its right to preview or
/// its arrangement of the soundboard changed.
pub fn options(options: &DeviceOptions) -> String {
    serde_json::json!({
        "type": "options", "keys": options.keys, "preview": options.preview, "boards": options.boards,
    })
    .to_string()
}

pub fn role(role: Role) -> String {
    serde_json::json!({ "type": "role", "role": role }).to_string()
}

/// An event with its payload as JSON text, put in without parsing it again.
pub fn event(name: &str, payload: &str) -> String {
    format!(r#"{{"type":"event","name":{},"payload":{payload}}}"#, serde_json::Value::from(name))
}

pub fn reply<T: Serialize>(id: u64, result: Result<T, Error>) -> String {
    let result = result.and_then(|value| serde_json::to_value(value).map_err(|e| Error::from(e.to_string())));
    match result {
        Ok(value) => serde_json::json!({ "type": "reply", "id": id, "ok": value }),
        Err(error) => {
            let mut error = serde_json::json!(error);
            name_files(&mut error);
            serde_json::json!({ "type": "reply", "id": id, "err": error })
        }
    }
    .to_string()
}

/// Leaves of every `path` in an error, also in the error it was caused by,
/// only the file's name: where it is on the host is no device's business.
fn name_files(error: &mut serde_json::Value) {
    let Some(fields) = error.as_object_mut() else { return };
    for (key, value) in fields {
        match value {
            serde_json::Value::String(path) if key == "path" => {
                if let Some(name) = path.rsplit(['/', '\\']).find(|part| !part.is_empty()) {
                    *path = name.to_owned();
                }
            }
            nested => name_files(nested),
        }
    }
}

pub(super) const PING: &str = r#"{"type":"ping"}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The page takes keys for the actions the server lets a device's keys do, and as many of them.
    #[test]
    fn the_page_has_the_same_actions_for_keys() {
        let page = include_str!("../../../../remote/src/keys.ts");
        let (_, list) = page.split_once("REMOTE_ACTIONS = [").unwrap();
        let (list, _) = list.split_once(']').unwrap();
        let names: Vec<&str> = list.split('\'').skip(1).step_by(2).collect();
        let actions = REMOTE_ACTIONS.map(|action| serde_json::to_value(action).unwrap());
        assert_eq!(actions.to_vec(), names);
        assert!(page.contains(&format!("KEYS_PER_ACTION = {};", jq_core::keys::KEYS_PER_ACTION)));
    }

    #[test]
    fn each_role_may_call_only_its_commands() {
        let go = || json!({ "action": { "action": "go" } });
        let watch = || json!({ "id": "w", "action": "start" });
        let nil = "00000000-0000-0000-0000-000000000000";
        // (command, args, pending, view, control)
        let table = [
            ("get_show", json!({}), false, true, true),
            ("get_language", json!({}), false, true, true),
            ("action", go(), false, false, true),
            ("stopwatch", watch(), false, false, true),
            ("set_own_keys", json!({ "keys": null }), false, false, true),
            ("local_preview", json!({ "cue": "00000000-0000-0000-0000-000000000000" }), false, true, true),
            ("hold_cue", json!({ "cue": nil, "held": true }), false, false, true),
            ("set_own_board", json!({ "show": nil, "page": null }), false, false, true),
            ("set_settings", json!({}), false, false, false),
            ("edit", json!({ "op": { "op": "undo" } }), false, false, false),
            ("open_show", json!({ "path": "/x" }), false, false, false),
            ("live_cue", json!({}), false, false, false),
            ("preview_at", json!({}), false, false, false),
        ];
        for (cmd, args, pending, view, control) in table {
            for (role, allowed) in [(Role::Pending, pending), (Role::View, view), (Role::Control, control)] {
                assert_eq!(decode(role, cmd, args.clone()).is_ok(), allowed, "{cmd} as {role:?}");
            }
        }
    }

    #[test]
    fn calls_are_decoded() {
        let call = decode(Role::Control, "action", json!({ "action": { "action": "go" } }));
        assert_eq!(call, Ok(Call::Action(Action::Go)));
        let call = decode(Role::Control, "stopwatch", json!({ "id": "w", "action": "reset" }));
        assert_eq!(call, Ok(Call::Stopwatch("w".into(), StopwatchAction::Reset)));
        assert!(decode(Role::Control, "action", json!({ "action": { "action": "nonsense" } })).is_err());
    }

    #[test]
    fn an_arrangement_names_buttons_and_their_cells() {
        let (show, page, button) = (uuid::Uuid::new_v4(), jq_show::PageId::new(), jq_show::ButtonId::new());
        let args = |column: u8| {
            let cells = json!({ button.0.to_string(): { "column": column, "row": 1 } });
            json!({ "show": show, "page": page, "cells": cells })
        };
        let call = decode(Role::Control, "set_own_board", args(3)).unwrap();
        let Call::SetOwnBoard(change) = call else { panic!("{call:?}") };
        assert_eq!((change.page, change.cells[&button]), (Some(page), jq_show::Cell::new(3, 1)));
        assert!(decode(Role::Control, "set_own_board", args(200)).is_err());
    }

    #[test]
    fn the_hosts_preview_is_not_for_remote_clients() {
        let preview =
            json!({ "action": { "action": "preview", "cue": "00000000-0000-0000-0000-000000000000" } });
        assert!(decode(Role::Control, "action", preview).is_err());
        assert!(decode(Role::Control, "action", json!({ "action": { "action": "stop_preview" } })).is_err());
    }

    #[test]
    fn own_keys_only_for_the_shows_global_actions() {
        let keys =
            |action: &str, code: &str| json!({ "keys": [{ "chord": { "code": code }, "action": action }] });
        let call = decode(Role::Control, "set_own_keys", keys("go", "F1")).unwrap();
        let Call::SetOwnKeys(Some(bound)) = call else { panic!("{call:?}") };
        assert_eq!(bound[0].action, ControlAction::Go);
        assert!(decode(Role::Control, "set_own_keys", keys("playhead_prev", "F2")).is_ok());
        for action in ["preview", "stop_preview", "stop_cue", "focus_goto", "volume_up"] {
            assert!(decode(Role::Control, "set_own_keys", keys(action, "F1")).is_err(), "{action}");
        }
        assert!(decode(Role::Control, "set_own_keys", keys("go", "Enter")).is_err(), "a fixed key");
        assert_eq!(
            decode(Role::Control, "set_own_keys", json!({ "keys": null })),
            Ok(Call::SetOwnKeys(None))
        );
        assert!(decode(Role::View, "set_own_keys", keys("go", "F1")).is_err());
    }

    #[test]
    fn an_error_names_a_file_without_its_folder() {
        use jq_i18n::Detail;
        let file = |path: &str| Detail::MediaFile {
            path: path.into(),
            reason: Box::new(Detail::MediaFile {
                path: "/home/op/b.wav".into(),
                reason: Box::new(Detail::MediaCorrupt),
            }),
        };
        for path in [r"C:\Users\op\a.wav", "/home/op/a.wav", "a.wav"] {
            let frame = reply::<()>(1, Err(file(path).into()));
            let parsed: serde_json::Value = serde_json::from_str(&frame).unwrap();
            assert_eq!(
                (&parsed["err"]["path"], &parsed["err"]["reason"]["path"]),
                (&json!("a.wav"), &json!("b.wav"))
            );
            assert!(!frame.contains("op"), "{frame}");
        }
    }

    #[test]
    fn frames_are_json() {
        let parsed: serde_json::Value = serde_json::from_str(&event("state", r#"{"a":1}"#)).unwrap();
        assert_eq!(parsed, json!({ "type": "event", "name": "state", "payload": { "a": 1 } }));
        let parsed: serde_json::Value = serde_json::from_str(&reply::<()>(3, Err("no".into()))).unwrap();
        assert_eq!(parsed, json!({ "type": "reply", "id": 3, "err": "no" }));
    }
}
