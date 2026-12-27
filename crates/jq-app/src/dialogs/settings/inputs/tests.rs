use std::sync::Arc;
use std::sync::mpsc::Receiver;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{TestAppContext, WeakEntity, WindowHandle};
use jq_audio::{CaptureInfo, InputDeviceInfo, ProgramInfo};
use jq_backend::backend::Request;
use jq_backend::session::{DirectSound, EditOp, InputDevices, InputStates};
use jq_core::error::Error;
use jq_core::{InputStatus, LocalSettings};
use jq_i18n::Detail;

use super::*;
use crate::errors::detail_text;
use crate::model::View;
use crate::store::StoreEvent;
use crate::testing::{click, draw, found};
use crate::widgets::Status;

type Dialog = WindowHandle<SettingsDialog>;

fn device(id: &str, channels: u16) -> InputDeviceInfo {
    InputDeviceInfo {
        id: id.into(),
        name: id.to_uppercase(),
        description: String::new(),
        channels: Some(channels),
        sample_rate: Some(48_000),
        is_default: false,
    }
}

fn on_device(device: &str, channels: &[u16]) -> InputPatch {
    InputPatch::new(InputSource::Device {
        host: Some("WASAPI".into()),
        device: Some(device.into()),
        channels: channels.to_vec(),
    })
}

/// The inputs "mic" (patched to the device "desk") and "line" (not patched).
fn view() -> View {
    let mut view = View::default();
    view.show.inputs = vec![Input::new("mic", "Lectern"), Input::new("line", "Projector")];
    view.settings.input_routing = [("mic".to_owned(), on_device("desk", &[1]))].into();
    view
}

fn dialog(cx: &mut TestAppContext, view: View, tab: SettingsTab) -> (Dialog, Receiver<Request>) {
    let (store, rx) = crate::testing::store_of(view, cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(tab), window, cx)
    });
    draw(window, cx);
    (window, rx)
}

fn named(window: Dialog, name: &str, cx: &mut TestAppContext) -> bool {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        !window.find_all_by_label(name).is_empty()
    })
    .unwrap()
}

/// What was sent, by kind.
#[derive(Default)]
struct Sent {
    heard: Vec<Option<InputPatches>>,
    listed: Vec<Option<String>>,
    /// How often the programs were listed.
    programs: usize,
    edits: Vec<EditOp>,
    settings: Vec<LocalSettings>,
}

/// Takes the requests out; the lists asked for are answered with `devices` and two programs, edits and settings with
/// `answer`.
fn sent(
    rx: &Receiver<Request>,
    devices: Option<Vec<InputDeviceInfo>>,
    answer: Option<Result<u64, Error>>,
) -> Sent {
    let mut sent = Sent::default();
    for request in rx.try_iter() {
        match request {
            Request::HearInputs(inputs) => sent.heard.push(inputs),
            Request::ListInputs(host, reply) => {
                if let Some(devices) = devices.clone() {
                    let name = host.clone().unwrap_or_else(|| "WASAPI".into());
                    let hosts = vec!["WASAPI".into(), "ASIO".into()];
                    let _ = reply.send(Ok(InputDevices { hosts, host: name, devices }));
                }
                sent.listed.push(host);
            }
            Request::ListPrograms(reply) => {
                if devices.is_some() {
                    let program = |name: &str, playing| ProgramInfo {
                        name: format!("{name}.exe"),
                        title: name.to_uppercase(),
                        playing,
                    };
                    let _ = reply.send(Ok(Some(vec![program("browser", true), program("player", false)])));
                }
                sent.programs += 1;
            }
            Request::Edit(op, reply) => {
                sent.edits.push(*op);
                if let Some(answer) = answer.clone() {
                    let _ = reply.send(answer);
                }
            }
            Request::SetSettings(settings, reply) => {
                sent.settings.push(*settings);
                if let Some(answer) = answer.clone() {
                    let _ = reply.send(answer);
                }
            }
            _ => {}
        }
    }
    sent
}

/// Answers the list of devices.
fn list(
    window: Dialog,
    rx: &Receiver<Request>,
    devices: Vec<InputDeviceInfo>,
    cx: &mut TestAppContext,
) -> Sent {
    let sent = sent(rx, Some(devices), None);
    cx.run_until_parked();
    draw(window, cx);
    sent
}

fn patch(window: Dialog, id: &str, cx: &mut TestAppContext) -> Option<InputPatch> {
    window.update(cx, |dialog, _, _| dialog.draft.input_routing.get(id).cloned()).unwrap()
}

/// Opening the settings for something else opens no input; the inputs' tab opens those patched, for their meters, and
/// leaving it closes them again, as does the dialog when it goes.
#[gpui_kit::test]
fn inputs_are_open_only_while_their_tab_is(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Device);
    let opened = sent(&rx, None, None);
    assert!(opened.heard.is_empty() && opened.listed.is_empty());
    click(window, "settings-tab-inputs", cx);
    let shown = sent(&rx, None, None);
    assert_eq!(shown.heard, [Some([("mic".to_owned(), on_device("desk", &[1]))].into())]);
    assert_eq!(shown.listed, [None]);
    click(window, "settings-tab-show", cx);
    let left = sent(&rx, None, None);
    assert_eq!(left.heard, [None]);
    assert!(left.listed.is_empty(), "listed once");
    click(window, "settings-tab-inputs", cx);
    assert_eq!(sent(&rx, None, None).heard.len(), 1);
    window.update(cx, |_, window, _| window.remove_window()).unwrap();
    assert_eq!(sent(&rx, None, None).heard, [None]);
}

/// A patch is tried as it is chosen, also from another tab, and stored only by "Apply".
#[gpui_kit::test]
fn a_patch_is_tried_until_applied(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2), device("box", 8)], cx);
    sent(&rx, None, None);
    window
        .update(cx, |dialog, _, cx| {
            set_source(dialog, 1, SourceChoice::Device(Some("box".into())), cx);
            set_channels(dialog, "line", vec![7, 8], cx);
        })
        .unwrap();
    let gain = window.update(cx, |dialog, _, _| dialog.fields.inputs.rows[1].gain.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        gain.update(cx, |gain, cx| gain.move_to(12.0, true, cx));
    })
    .unwrap();
    let chosen = InputPatch { gain_db: 12.0, ..on_device("box", &[7, 8]) };
    assert_eq!(patch(window, "line", cx), Some(chosen.clone()));
    let tried = sent(&rx, None, None);
    assert_eq!(tried.heard.last().unwrap().as_ref().unwrap()["line"], chosen);
    assert!(tried.settings.is_empty());
    assert!(found(window, "settings-changed-inputs", cx));
    click(window, "settings-tab-show", cx);
    assert!(sent(&rx, None, None).heard.is_empty(), "still tried");
    click(window, "dialog-apply", cx);
    let applied = sent(&rx, None, None);
    assert!(applied.edits.is_empty());
    assert_eq!(applied.settings.len(), 1);
    assert_eq!(applied.settings[0].input_routing["line"], chosen);
    assert_eq!(applied.settings[0].input_routing["mic"], on_device("desk", &[1]));
}

/// While the devices are looked for the select waits, with the stored one's last known name; one that is not found
/// stays chosen, marked. "Search again" asks for its host.
#[gpui_kit::test]
fn a_missing_device_stays_chosen(cx: &mut TestAppContext) {
    let mut view = view();
    view.settings.input_names = [("desk".to_owned(), "Mixing desk".to_owned())].into();
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    let loading = |cx: &mut TestAppContext| {
        window.update(cx, |dialog, _, _| dialog.fields.inputs.lists.is_loading(Some("WASAPI"))).unwrap()
    };
    assert!(loading(cx));
    // Disabled: it asks for nothing more.
    click(window, ("input-reload", 0usize), cx);
    assert_eq!(list(window, &rx, vec![device("box", 8)], cx).listed, [None]);
    assert!(!loading(cx));
    assert_eq!(patch(window, "mic", cx), Some(on_device("desk", &[1])));
    let labels = window
        .update(cx, |dialog, _, cx| {
            let view = &dialog.store.read(cx).show.as_ref().unwrap().view;
            let listed = dialog.fields.inputs.lists.devices(Some("WASAPI"));
            let current = SourceChoice::of(dialog.draft.input_routing.get("mic"));
            let usable = usable(listed.unwrap(), Some("WASAPI"), None);
            let choices = source_choices(&current, listed, &usable, &[], false, false, view);
            choices.iter().map(|choice| choice.label.to_string()).collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(
        labels,
        [t!("inputs.not_patched"), "BOX".into(), t!("device.not_found", name = "Mixing desk")]
    );
    assert!(sent(&rx, None, None).settings.is_empty());
    click(window, ("input-reload", 0usize), cx);
    assert_eq!(sent(&rx, None, None).listed, [Some("WASAPI".to_owned())]);
}

/// Devices of another host are listed when it is chosen; what was patched goes with the choice, its gain comes back.
#[gpui_kit::test]
fn another_host_offers_its_devices(cx: &mut TestAppContext) {
    let mut view = view();
    view.settings.input_routing.get_mut("mic").unwrap().gain_db = 20.0;
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    assert!(named(window, &t!("inputs.host_of", input = "Lectern"), cx), "there are several");
    window.update(cx, |dialog, _, cx| set_host(dialog, 0, "ASIO".into(), cx)).unwrap();
    draw(window, cx);
    assert_eq!(patch(window, "mic", cx), None);
    let asked = list(window, &rx, vec![device("asio:stage", 32)], cx);
    assert_eq!(asked.listed, [Some("ASIO".to_owned())]);
    assert_eq!(asked.heard.last(), Some(&Some(InputPatches::new())), "nothing is taken in meanwhile");
    window
        .update(cx, |dialog, _, cx| {
            set_source(dialog, 0, SourceChoice::Device(Some("asio:stage".into())), cx);
        })
        .unwrap();
    let source = InputSource::Device {
        host: Some("ASIO".into()),
        device: Some("asio:stage".into()),
        channels: vec![1],
    };
    assert_eq!(patch(window, "mic", cx), Some(InputPatch { source, gain_db: 20.0 }));
}

/// Lets the show have these inputs, as an edit in their dialog does.
fn set_inputs(window: Dialog, inputs: Vec<Input>, cx: &mut TestAppContext) {
    window
        .update(cx, |dialog, _, cx| {
            dialog.store.update(cx, |store, cx| {
                store.show.as_mut().unwrap().view.show.inputs = inputs;
                cx.notify();
            });
        })
        .unwrap();
    draw(window, cx);
}

/// The rows are the show's inputs, in its order and by its names. One added meanwhile can be patched; one that is gone is
/// not taken in any more, and its patch stays stored as it was, whatever was tried.
#[gpui_kit::test]
fn the_rows_follow_the_show(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    window.update(cx, |dialog, _, cx| set_channels(dialog, "mic", vec![2], cx)).unwrap();
    sent(&rx, None, None);
    set_inputs(window, vec![Input::new("line", "Screen"), Input::new("new", "Host")], cx);
    for (name, shown) in [("Screen", true), ("Host", true), ("Lectern", false), ("Projector", false)] {
        assert_eq!(named(window, &t!("inputs.source_of", input = name), cx), shown, "{name}");
    }
    assert_eq!(sent(&rx, None, None).heard.last(), Some(&None), "nothing patched is left");
    let dirty =
        |cx: &mut TestAppContext| window.update(cx, |dialog, _, cx| dialog.draft_state(cx).dirty).unwrap();
    assert!(!dirty(cx));
    window
        .update(cx, |dialog, _, cx| {
            set_source(dialog, 1, SourceChoice::Device(Some("desk".into())), cx);
        })
        .unwrap();
    assert!(dirty(cx));
    click(window, "dialog-apply", cx);
    let applied = sent(&rx, None, None);
    assert!(applied.edits.is_empty(), "the list is edited in its own dialog");
    assert_eq!(applied.settings[0].input_routing["new"], on_device("desk", &[1]));
    assert_eq!(applied.settings[0].input_routing["mic"], on_device("desk", &[1]), "for an undo");
    // Undone.
    set_inputs(window, view().show.inputs, cx);
    assert_eq!(patch(window, "mic", cx), Some(on_device("desk", &[1])));
    assert_eq!(sent(&rx, None, None).heard.last().unwrap().as_ref().unwrap().len(), 1);
}

/// What the inputs are on this computer can be set in show mode too.
#[gpui_kit::test]
fn show_mode_does_not_lock_the_patch(cx: &mut TestAppContext) {
    let mut view = view();
    view.settings.show_mode = true;
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    window.update(cx, |dialog, _, cx| set_channels(dialog, "mic", vec![2], cx)).unwrap();
    click(window, "dialog-apply", cx);
    let applied = sent(&rx, None, None);
    assert_eq!(applied.settings[0].input_routing["mic"], on_device("desk", &[2]));
}

/// With inputs and without any, a button leads to their dialog.
#[gpui_kit::test]
fn the_way_to_the_list_is_always_there(cx: &mut TestAppContext) {
    for view in [View::default(), view()] {
        let empty = view.show.inputs.is_empty();
        let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
        assert_eq!(sent(&rx, None, None).heard.is_empty(), empty);
        assert_eq!(found(window, ("input-row", 0usize), cx), !empty);
        let store = window.update(cx, |dialog, _, _| dialog.store.clone()).unwrap();
        let opened = std::rc::Rc::new(std::cell::Cell::new(None));
        let _subscription = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::OpenDialog(kind) = event {
                    opened.set(Some(*kind));
                }
            })
        });
        click(window, "open-inputs", cx);
        assert_eq!(opened.get(), Some(DialogKind::Inputs));
    }
}

/// A program patched elsewhere goes through the dialog as it is, with its options; only its gain can be set.
#[gpui_kit::test]
fn a_program_stays_patched(cx: &mut TestAppContext) {
    let program = InputPatch {
        source: InputSource::Program { name: "player.exe".into(), take_over: true },
        gain_db: -3.0,
    };
    let mut view = view();
    view.settings.input_routing.insert("line".into(), program.clone());
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    let shown = list(window, &rx, vec![device("desk", 2)], cx);
    assert_eq!(shown.heard[0].as_ref().unwrap()["line"], program);
    let current = SourceChoice::of(Some(&program));
    let choices = source_choices(&current, None, &[], &[], false, false, &View::default());
    assert_eq!(choices.last().unwrap().label.as_ref(), "player.exe");
    assert!(!found(window, ("input-channels", 1usize), cx));
    window.update(cx, |dialog, _, cx| set_channels(dialog, "mic", vec![2], cx)).unwrap();
    click(window, "dialog-apply", cx);
    assert_eq!(sent(&rx, None, None).settings[0].input_routing["line"], program);
}

/// A program is patched with its gain only, whatever the host; the devices stay on offer. The list is asked for once,
/// and again with the devices.
#[gpui_kit::test]
fn a_program_is_patched_and_tried(cx: &mut TestAppContext) {
    let mut view = view();
    view.settings.input_routing.get_mut("mic").unwrap().gain_db = 6.0;
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    assert_eq!(list(window, &rx, vec![device("desk", 2)], cx).programs, 1);
    let choose = |source: SourceChoice, cx: &mut TestAppContext| {
        window.update(cx, |dialog, _, cx| set_source(dialog, 0, source, cx)).unwrap();
        draw(window, cx);
    };
    choose(SourceChoice::Program("player.exe".into()), cx);
    let source = InputSource::Program { name: "player.exe".into(), take_over: false };
    let patched = InputPatch { source, gain_db: 6.0 };
    assert_eq!(patch(window, "mic", cx), Some(patched.clone()));
    let tried = sent(&rx, None, None);
    assert_eq!(tried.heard.last().unwrap().as_ref().unwrap()["mic"], patched);
    assert_eq!(tried.programs, 0);
    assert!(!found(window, ("input-channels", 0usize), cx));
    assert!(!found(window, ("input-host", 0usize), cx));
    assert!(named(window, &t!("inputs.gain_of", input = "Lectern"), cx));
    // It does not run: that is said, and it stays chosen.
    let reason = Detail::AudioProgramNotRunning { name: "PLAYER".into() };
    let gone = state(InputStatus::NotFound(reason), 0);
    let text = state_text(&patched, &gone, Vec::new()).1;
    window
        .update(cx, |dialog, _, cx| {
            dialog.store.update(cx, |store, cx| {
                store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), gone)]));
                cx.notify();
            });
        })
        .unwrap();
    assert!(named(window, &text, cx));
    click(window, ("input-reload", 0usize), cx);
    let again = list(window, &rx, vec![device("desk", 2)], cx);
    assert_eq!((again.listed, again.programs), (vec![Some("WASAPI".to_owned())], 1));
    choose(SourceChoice::Device(Some("desk".into())), cx);
    assert_eq!(patch(window, "mic", cx), Some(InputPatch { gain_db: 6.0, ..on_device("desk", &[1]) }));
}

/// Where programs can be taken over, that is chosen beside the gain, for all inputs of the program, with what it means
/// below. Elsewhere nothing of it shows.
#[gpui_kit::test]
fn a_program_is_copied_or_taken_over(cx: &mut TestAppContext) {
    let program = |take_over| InputPatch::new(InputSource::Program { name: "player.exe".into(), take_over });
    for takes_over in [false, true] {
        let mut view = view();
        view.settings.input_routing =
            [("mic".to_owned(), program(false)), ("line".to_owned(), program(false))].into();
        let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
        window
            .update(cx, |dialog, _, cx| {
                dialog.fields.inputs.takes_over = takes_over;
                cx.notify();
            })
            .unwrap();
        list(window, &rx, vec![device("desk", 2)], cx);
        assert_eq!(found(window, ("input-mode", 0usize), cx), takes_over);
        if !takes_over {
            continue;
        }
        sent(&rx, None, None);
        cx.simulate_window_resize(window.into(), gpui_kit::size(px(640.0), px(800.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let mode = window.find(("input-mode", 0usize)).bounds();
            let meter = window.within(("input-row", 0usize)).find("meter").bounds();
            assert!(mode.right() <= meter.left());
            window.within(("input-mode", 0usize)).click(("toggle", 1usize), cx);
        })
        .unwrap();
        draw(window, cx);
        assert_eq!(patch(window, "mic", cx), Some(program(true)));
        assert_eq!(patch(window, "line", cx), Some(program(true)), "the program as a whole");
        let tried = sent(&rx, None, None).heard.pop().unwrap().unwrap();
        assert_eq!(tried["mic"], program(true));
    }
}

fn state(status: InputStatus, xruns: u32) -> LiveInput {
    let info = CaptureInfo {
        host: "WASAPI".into(),
        device: "Desk".into(),
        sample_rate: 44_100,
        channels: 2,
        ..CaptureInfo::default()
    };
    let runs = matches!(status, InputStatus::Running | InputStatus::Silent | InputStatus::Muted);
    let device = runs.then_some(info);
    LiveInput { status, device, xruns, direct: None }
}

#[test]
fn the_state_says_what_runs_and_what_is_wrong() {
    let said_of = |patch: &InputPatch, status, xruns| {
        let state = state(status, xruns);
        state_text(patch, &state, running_on(&state))
    };
    let desk = on_device("desk", &[1]);
    let said = |status, xruns| said_of(&desk, status, xruns);
    let on = format!("Desk · 44100 Hz · {}", t!("header.channels", count = 2));
    assert_eq!(said(InputStatus::Opening, 0), (Status::Off, t!("inputs.opening")));
    assert_eq!(said(InputStatus::Running, 0), (Status::Running, format!("{} · {on}", t!("device.running"))));
    let (status, text) = said(InputStatus::Running, 3);
    assert_eq!(status, Status::Warning);
    assert!(text.ends_with(&t!("inputs.dropouts", count = 3)));
    assert_eq!(said(InputStatus::Silent, 0), (Status::Warning, format!("{} · {on}", t!("inputs.silent"))));
    // A program that plays nothing just now is as it should be.
    let source = InputSource::Program { name: "player.exe".into(), take_over: false };
    let program = InputPatch::new(source);
    let waits = format!("{} · {} · {on}", t!("device.running"), t!("input.no_signal"));
    assert_eq!(said_of(&program, InputStatus::Silent, 0), (Status::Off, waits));
    let muted = said_of(&program, InputStatus::Muted, 0);
    assert_eq!(muted, (Status::Warning, format!("{} · {on}", t!("inputs.muted"))));
    assert_eq!(said_of(&program, InputStatus::Silent, 2).0, Status::Warning, "dropouts are one");
    let gone = Detail::AudioInputNotFound { name: "Desk".into() };
    let (status, text) = said(InputStatus::NotFound(gone.clone()), 0);
    assert_eq!((status, text), (Status::Error, t!("inputs.not_found", reason = detail_text(&gone))));
    let (status, text) = said(InputStatus::Failed(Detail::AudioInputDenied), 0);
    assert_eq!(status, Status::Error);
    assert!(text.contains(&detail_text(&Detail::AudioInputDenied)));
}

/// The state shows as it comes, "Opening …" before the first; one that failed marks the tab.
#[gpui_kit::test]
fn the_state_of_each_input_shows(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    assert!(named(window, &t!("inputs.opening"), cx));
    assert!(!found(window, ("input-state", 1usize), cx), "not patched");
    assert!(!found(window, "settings-problem-inputs", cx));
    let failed = state(InputStatus::Failed(Detail::AudioInputDenied), 0);
    let text = state_text(&on_device("desk", &[1]), &failed, Vec::new()).1;
    window
        .update(cx, |dialog, _, cx| {
            dialog.store.update(cx, |store, cx| {
                store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), failed)]));
                cx.notify();
            });
        })
        .unwrap();
    assert!(named(window, &text, cx));
    assert!(found(window, "settings-problem-inputs", cx));
}

/// Below the state it says where a program is also heard, with the system's volume mixer where that has an address, also
/// for a program that is muted there.
#[gpui_kit::test]
fn where_a_program_is_also_heard_shows(cx: &mut TestAppContext) {
    let mut view = view();
    let program = InputPatch::new(InputSource::Program { name: "player.exe".into(), take_over: false });
    view.settings.input_routing = [("mic".to_owned(), program)].into();
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    let speakers = || DirectSound::Elsewhere(vec!["Speakers".into()]);
    for (status, direct, line, mixer) in [
        (InputStatus::Running, None, None, false),
        (InputStatus::Muted, None, None, true),
        (InputStatus::Running, Some(speakers()), Some("Speakers"), true),
        (InputStatus::Running, Some(DirectSound::Doubled), Some("Heard twice"), true),
    ] {
        let state = LiveInput { direct, ..state(status, 0) };
        window
            .update(cx, |dialog, _, cx| {
                dialog.store.update(cx, |store, cx| {
                    store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), state)]));
                    cx.notify();
                });
            })
            .unwrap();
        draw(window, cx);
        let said = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let line = window.try_find(("input-direct", 0usize))?;
                line.label().map(|label| label.to_string())
            })
            .unwrap();
        assert_eq!(said.is_some(), line.is_some());
        assert!(line.is_none_or(|part| said.unwrap().contains(part)));
        let opens = named(window, &t!("inputs.open_mixer_of", input = "Lectern"), cx);
        assert_eq!(opens, mixer && cfg!(windows));
    }
}

/// The state is as wide as its text, not as its column, so its tooltip is centred on the text; a long one wraps.
#[gpui_kit::test]
fn the_state_is_as_wide_as_its_text(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    let mut bounds = |status: InputStatus| {
        let state = state(status, 0);
        window
            .update(cx, |dialog, _, cx| {
                dialog.store.update(cx, |store, cx| {
                    store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), state)]));
                    cx.notify();
                });
            })
            .unwrap();
        draw(window, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let meter = window.within(("input-row", 0usize)).find("meter").bounds();
            (window.find(("input-state", 0usize)).bounds(), meter)
        })
        .unwrap()
    };
    let (short, meter) = bounds(InputStatus::Silent);
    let name = "A very long device name ".repeat(20);
    let (long, _) = bounds(InputStatus::NotFound(Detail::AudioInputNotFound { name }));
    assert!(short.size.width > px(40.0) && short.size.width < long.size.width, "{short:?}, {long:?}");
    assert!(long.right() <= meter.left() && long.size.height > short.size.height, "{long:?}");
}

/// Everything of a row stays inside the panel, also of a narrow dialog, and the meter is as high as what is beside it.
#[gpui_kit::test]
fn the_rows_fit_a_narrow_dialog(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    for width in [1200.0, 760.0, 640.0] {
        cx.simulate_window_resize(window.into(), gpui_kit::size(px(width), px(800.0)));
        draw(window, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let panel = window.find("settings-panel-inputs").bounds();
            let row = window.find(("input-row", 0usize)).bounds();
            assert!(row.right() <= panel.right());
            let state = window.find(("input-state", 0usize)).bounds();
            let named = |window: &mut Window, name: String| window.find_all_by_label(&name)[0].bounds();
            let source = named(window, t!("inputs.source_of", input = "Lectern"));
            let channels = named(window, t!("inputs.channels_of", input = "Lectern"));
            let meter = window.within(("input-row", 0usize)).find("meter").bounds();
            for part in [state, source, channels] {
                assert!(part.left() >= row.left() && part.right() <= meter.left(), "at {width}");
            }
            for part in [source, channels] {
                assert!(part.size.width > px(100.0), "at {width}");
            }
            // As wide as its text, which stays on one line.
            assert!(state.size.width > px(40.0) && state.size.height < px(20.0), "{state:?} at {width}");
            assert!(meter.top() <= source.top() && meter.bottom() >= state.bottom() - px(1.0));
        })
        .unwrap();
    }
}

/// Stereo takes any channel for each side, and swaps them; it is tried at once.
#[gpui_kit::test]
fn stereo_has_a_channel_for_each_side(cx: &mut TestAppContext) {
    let mut view = view();
    view.settings.input_routing.insert("mic".into(), on_device("desk", &[2, 5]));
    let (window, rx) = dialog(cx, view, SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 8)], cx);
    cx.simulate_window_resize(window.into(), gpui_kit::size(px(640.0), px(800.0)));
    draw(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window.within(("input-row", 0usize));
        let meter = row.find("meter").bounds();
        for id in ["input-left", "input-right"] {
            assert!(window.find((id, 0usize)).bounds().right() <= meter.left(), "{id}");
        }
        assert!(window.try_find(("input-channels", 0usize)).is_none());
        window.click(("input-swap", 0usize), cx);
    })
    .unwrap();
    let swapped = window.read_with(cx, |dialog, _| dialog.draft.input_routing["mic"].clone()).unwrap();
    assert_eq!(swapped, on_device("desk", &[5, 2]));
}

/// The rows' names follow the language, and every control of a row has one of its own.
#[gpui_kit::test]
fn the_rows_follow_the_language(cx: &mut TestAppContext) {
    // Nothing listens: what it asks for is refused.
    let (store, _) = crate::testing::store_of(view(), cx);
    crate::i18n::testing::follows_the_language(cx, |window, cx| {
        SettingsDialog::new(store.clone(), WeakEntity::new_invalid(), Some(SettingsTab::Inputs), window, cx)
    });
}

/// Lists that are read again by themselves lock nothing meanwhile, and a failure leaves them as they are.
#[gpui_kit::test]
fn lists_are_refreshed_quietly(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, view(), SettingsTab::Inputs);
    list(window, &rx, vec![device("desk", 2)], cx);
    let refresh = |cx: &mut TestAppContext| {
        window
            .update(cx, |dialog, _, cx| {
                lists::refresh_devices(dialog, None, cx).detach();
                lists::refresh_programs(dialog, cx).detach();
                let lists = &dialog.fields.inputs.lists;
                assert!(!lists.is_loading(None) && !lists.is_loading_programs());
            })
            .unwrap();
    };
    let known = |cx: &mut TestAppContext| {
        window
            .update(cx, |dialog, _, _| {
                let lists = &dialog.fields.inputs.lists;
                (lists.devices(None).map(<[_]>::len), lists.programs().len())
            })
            .unwrap()
    };
    refresh(cx);
    let asked = list(window, &rx, vec![device("desk", 2), device("box", 8)], cx);
    assert_eq!((asked.listed, asked.programs), (vec![None], 1));
    assert_eq!(known(cx), (Some(2), 2));
    refresh(cx);
    for request in rx.try_iter() {
        match request {
            Request::ListInputs(_, reply) => drop(reply.send(Err(Error::from(Detail::AudioNoDefaultDevice)))),
            Request::ListPrograms(reply) => drop(reply.send(Err(Error::from(Detail::AudioNoDefaultDevice)))),
            _ => {}
        }
    }
    cx.run_until_parked();
    assert_eq!(known(cx), (Some(2), 2));
}
