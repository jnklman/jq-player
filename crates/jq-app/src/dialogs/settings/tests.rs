use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, WindowHandle};

use super::*;
use crate::model::{ShowModel, View};
use crate::testing::settings as sent;

fn dialog(
    cx: &mut TestAppContext,
    tab: Option<SettingsTab>,
) -> (WindowHandle<SettingsDialog>, Receiver<Request>) {
    let (store, rx) = crate::testing::store_of(View::default(), cx);
    let window =
        cx.add_window(|window, cx| SettingsDialog::new(store, WeakEntity::new_invalid(), tab, window, cx));
    (window, rx)
}

fn found(window: &mut Window, id: &str) -> bool {
    window.try_find(gpui_kit::ElementId::Name(id.to_owned().into())).is_some()
}

/// The open tab shows; a click on another opens it. A change counts in the footer and marks its tab; "Apply" sends
/// the settings and the dialog stays open.
#[gpui_kit::test]
fn edits_and_applies_the_settings(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, None);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-device"));
        assert!(!found(window, "settings-panel-show"));
        window.click("settings-tab-show", cx);
        window.render_frame(cx);
        assert!(found(window, "settings-panel-show"));
        assert!(!found(window, "settings-changed-show"));
        // Nothing changed: nothing to apply.
        window.click("dialog-apply", cx);
    })
    .unwrap();
    assert!(sent(&rx).is_empty());
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.fade_all = 7.5;
            dialog.draft.wheel = jq_core::WheelMode::Playhead;
            assert!(dialog.draft_state(cx).can_apply());
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-changed-show") && found(window, "settings-changed-ui"));
        assert!(!found(window, "settings-changed-media"));
        window.click("dialog-apply", cx);
    })
    .unwrap();
    let sent = sent(&rx);
    let [settings] = &sent[..] else {
        panic!("one change: {sent:?}");
    };
    assert_eq!((settings.fade_all, settings.wheel), (7.5, jq_core::WheelMode::Playhead));
    assert!(window.update(cx, |dialog, _, _| dialog.saving).unwrap(), "waits for the answer, still open");
}

/// A search shows every tab with hits, only the rows it finds; Enter leaves the field and keeps the search, Esc clears
/// it and leaves the field.
#[gpui_kit::test]
fn the_search_finds_rows_in_every_tab(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, Some(SettingsTab::Device));
    let peak_cache = format!("setting-{}", t!("media_tab.peak_cache"));
    let watch = format!("setting-{}", t!("media_tab.watch"));
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| {
                search.set_value(t!("media_tab.peak_cache"), window, cx);
                search.focus(window, cx);
            });
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-media"));
        assert!(!found(window, "settings-panel-device"));
        assert!(found(window, &peak_cache));
        assert!(!found(window, &watch), "a row the search leaves out");
    })
    .unwrap();
    cx.simulate_keystrokes(window.into(), "enter");
    window
        .update(cx, |dialog, window, cx| {
            assert!(!dialog.search.focus_handle(cx).is_focused(window), "Enter leaves the field");
            assert_eq!(dialog.query(cx), t!("media_tab.peak_cache"), "and keeps the search");
            dialog.search.update(cx, |search, cx| {
                search.set_value("nothing like this", window, cx);
                search.focus(window, cx);
            });
            dialog.escape(window, cx);
            assert!(dialog.query(cx).is_empty(), "Esc clears the search");
            assert!(!dialog.search.focus_handle(cx).is_focused(window), "and leaves the field");
        })
        .unwrap();
}

/// The audio menu opens the dialog at the device tab.
#[gpui_kit::test]
fn opens_at_a_tab(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, Some(SettingsTab::Media));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-media"));
    })
    .unwrap();
}

fn dialog_with(
    cx: &mut TestAppContext,
    tab: SettingsTab,
) -> (WindowHandle<SettingsDialog>, Receiver<Request>) {
    let mut view = View::default();
    view.show.busses = vec![jq_show::Bus::new("main", "Main")];
    view.show.devices = vec![jq_show::NetDevice {
        id: "desk".into(),
        name: "Desk".into(),
        host: "10.0.0.2".into(),
        port: 8000,
        template: None,
    }];
    let (store, rx) = crate::testing::store_of(view, cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(tab), window, cx)
    });
    (window, rx)
}

/// Types `typed` into `input` after emptying it.
fn type_into(
    window: WindowHandle<SettingsDialog>,
    cx: &mut TestAppContext,
    input: impl Fn(&SettingsDialog) -> Entity<InputState>,
    typed: &str,
) {
    window
        .update(cx, |dialog, window, cx| {
            let input = input(dialog);
            input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| window.input(typed, cx)).unwrap();
}

/// The preview's pair is chosen from those of neighbouring channels. The preview's device and channel rows show with the
/// mode that has them.
#[gpui_kit::test]
fn routes_the_preview(cx: &mut TestAppContext) {
    let (window, _rx) = dialog_with(cx, SettingsTab::Routing);
    let device_row = format!("setting-{}", t!("midi_fields.device"));
    let channel_row = format!("setting-{}", t!("routing.preview_channels_row"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!found(window, &channel_row), "no preview");
    })
    .unwrap();
    window
        .update(cx, |dialog, _, cx| {
            let setup = dialog.setup.clone();
            setup.set_preview_mode(&mut dialog.draft, crate::audio_setup::PreviewMode::Main);
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, &channel_row) && !found(window, &device_row));
    })
    .unwrap();
    // Below the matrix.
    window
        .update(cx, |dialog, _, cx| {
            dialog.scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-10_000.0)));
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("settings-preview-channels", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let second = ("menu-item", 1usize);
        let label = t!("routing.pair", first = 2, second = 3);
        assert_eq!(window.find(second).label(), Some(label.as_str()));
        window.click(second, cx);
    })
    .unwrap();
    cx.run_until_parked();
    window.update(cx, |dialog, _, _| assert_eq!(dialog.draft.preview_channel, Some(2))).unwrap();
}

/// The preview's level is heard as its slider moves, its bottom as silence, but only "Apply" sets it: a dialog that goes
/// takes back what was tried.
#[gpui_kit::test]
fn the_preview_level_is_tried_until_applied(cx: &mut TestAppContext) {
    let (window, rx) = dialog_with(cx, SettingsTab::Routing);
    // (The second row of that name: the timecode has a level as well.)
    let row = format!("setting-{}-2", t!("routing.preview_level_row"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!found(window, &row), "no preview");
    })
    .unwrap();
    let slider = window
        .update(cx, |dialog, _, cx| {
            dialog.draft.preview_channel = Some(3);
            dialog.initial = dialog.draft.clone();
            cx.notify();
            dialog.fields.routing.preview_level.clone()
        })
        .unwrap();
    let heard = || -> Vec<Option<f64>> {
        let heard = rx.try_iter().filter_map(|request| match request {
            Request::HearPreviewLevel(db) => Some(db),
            Request::SetSettings(..) => panic!("set without “Apply”"),
            _ => None,
        });
        heard.collect()
    };
    let moved = |cx: &mut TestAppContext, level: f64, end: bool| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(found(window, &row));
            slider.update(cx, |slider, cx| slider.move_to(level, end, cx));
        })
        .unwrap();
        heard()
    };
    assert_eq!(moved(cx, -60.0, false), [Some(jq_show::SILENCE_DB)]);
    assert_eq!(moved(cx, -7.52, false), [Some(-7.5)]);
    assert_eq!(moved(cx, -8.0, true), [Some(-8.0)]);
    let draft = |cx: &mut TestAppContext| {
        window
            .update(cx, |dialog, _, cx| (dialog.draft.preview_level_db, dialog.draft_state(cx).dirty))
            .unwrap()
    };
    assert_eq!(draft(cx), (-8.0, true));
    window.update(cx, |dialog, window, cx| dialog.apply(window, cx)).unwrap();
    // (Taken out unanswered: its reply goes, so nothing waits for it.)
    let set: Vec<f64> = sent(&rx).iter().map(|settings| settings.preview_level_db).collect();
    assert_eq!(set, [-8.0]);
    window.update(cx, |_, window, _| window.remove_window()).unwrap();
    assert_eq!(heard(), [None]);
}

/// The MIDI tab's description, which has a link in it, is a line as the other tabs' are, `space(1)` under the title.
#[gpui_kit::test]
fn a_description_with_a_link_sits_as_the_others(cx: &mut TestAppContext) {
    let (window, _rx) = dialog_with(cx, SettingsTab::Midi);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = window.find("settings-panel-midi").bounds();
        let link = window.find("settings-midi-keys").bounds();
        assert_eq!(link.size.height, text::XS.line);
        assert_eq!(link.origin.y - panel.origin.y, space(4.5) + text::BASE.line + space(1.0));
    })
    .unwrap();
}

/// The MSC device ID and the OSC port are typed live; a device's address on this machine is set by typing and
/// removed by emptying its field.
#[gpui_kit::test]
fn sets_the_midi_and_osc_ports(cx: &mut TestAppContext) {
    let (window, _rx) = dialog_with(cx, SettingsTab::Midi);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-midi"));
        assert!(found(window, "settings-midi-input"));
    })
    .unwrap();
    type_into(window, cx, |dialog| dialog.fields.ports.msc.clone(), "12");
    window
        .update(cx, |dialog, window, cx| {
            assert_eq!(dialog.draft.msc_device, Some(12));
            dialog.open_tab(SettingsTab::Osc, window, cx);
        })
        .unwrap();
    type_into(window, cx, |dialog| dialog.fields.ports.osc_listen.clone(), "9000");
    type_into(window, cx, |dialog| dialog.fields.ports.osc_text_listen.clone(), "53535");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "setting-Desk"));
    })
    .unwrap();
    type_into(window, cx, |dialog| dialog.fields.ports.hosts["desk"].clone(), " 10.0.0.9:9000");
    window
        .update(cx, |dialog, _, _| {
            assert_eq!(dialog.draft.osc_listen, Some(9000));
            assert_eq!(dialog.draft.osc_text_listen, Some(53535));
            assert_eq!(dialog.draft.osc_hosts.get("desk").map(String::as_str), Some("10.0.0.9:9000"));
        })
        .unwrap();
    type_into(window, cx, |dialog| dialog.fields.ports.hosts["desk"].clone(), " ");
    window.update(cx, |dialog, _, _| assert!(dialog.draft.osc_hosts.is_empty())).unwrap();
}

/// The addresses OSC may come from show once only they may send: a field each and an empty one for the next. One that
/// is emptied goes when it is left.
#[gpui_kit::test]
fn limits_whom_osc_is_taken_from(cx: &mut TestAppContext) {
    let (window, rx) = dialog_with(cx, SettingsTab::Osc);
    let draw = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    };
    let shown = |cx: &mut TestAppContext| -> Vec<String> {
        draw(cx);
        window
            .update(cx, |dialog, _, cx| {
                let fields = &dialog.fields.ports.osc_allowed;
                fields.iter().map(|field| field.input.read(cx).value().to_string()).collect()
            })
            .unwrap()
    };
    assert!(shown(cx).is_empty());
    cx.update_window(window.into(), |_, window, cx| window.click("settings-osc-allow-only", cx)).unwrap();
    assert_eq!(shown(cx), [""]);
    for (index, address) in ["10.0.0.5", "10.0.0.6", "10.1.0.0/16"].into_iter().enumerate() {
        type_into(window, cx, |dialog| dialog.fields.ports.osc_allowed[index].input.clone(), address);
        assert_eq!(shown(cx).len(), index + 2);
    }
    // Emptied, it stays while it is typed into.
    type_into(window, cx, |dialog| dialog.fields.ports.osc_allowed[1].input.clone(), " ");
    assert_eq!(shown(cx), ["10.0.0.5", " ", "10.1.0.0/16", ""]);
    window
        .update(cx, |dialog, window, cx| {
            let last = dialog.fields.ports.osc_allowed[3].input.clone();
            last.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
    assert_eq!(shown(cx), ["10.0.0.5", "10.1.0.0/16", ""]);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = sent(&rx);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].osc_allow_only);
    assert_eq!(sent[0].osc_allowed, ["10.0.0.5", "10.1.0.0/16"]);
    // Set from elsewhere, the fields follow once none is typed into.
    window
        .update(cx, |dialog, window, cx| {
            dialog.draft.osc_allowed = vec!["10.0.0.9".into()];
            window.blur(cx);
            cx.notify();
        })
        .unwrap();
    assert_eq!(shown(cx), ["10.0.0.9", ""]);
}

fn keys_dialog(cx: &mut TestAppContext) -> (WindowHandle<SettingsDialog>, Receiver<Request>) {
    use jq_core::keys::{ControlAction, default_keys, fixed_keys};
    let mut view = View { default_keys: default_keys(), fixed_keys: fixed_keys(), ..View::default() };
    view.settings.keys = default_keys();
    view.settings.midi = vec![jq_core::midi::MidiBinding {
        trigger: jq_show::MidiTrigger::Note { channel: 0, note: 60 },
        action: ControlAction::Go,
    }];
    let (store, rx) = crate::testing::store_of(view, cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(SettingsTab::Keys), window, cx)
    });
    (window, rx)
}

/// A key taken from another action moves with a note; a reserved key is refused with one; the changed action gets
/// its dot and reset; the filter shows only changed actions; "Keys to default" puts everything back.
#[gpui_kit::test]
fn binds_keys_to_actions(cx: &mut TestAppContext) {
    use jq_core::keys::ControlAction as A;
    let (window, _rx) = keys_dialog(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-keys"));
        assert!(found(window, "shortcut-Go-row") && found(window, "shortcut-FocusGoto-row"));
        assert!(!found(window, "shortcut-Go-changed"));
    })
    .unwrap();
    window
        .update(cx, |dialog, _, cx| {
            // F, which fades all by default.
            dialog.set_key(A::Go, 1, Some(jq_show::Chord::new("KeyF", "f")), cx);
            let ctrl_s = jq_show::Chord { ctrl: true, ..jq_show::Chord::new("KeyS", "s") };
            dialog.set_key(A::StopAll, 0, Some(ctrl_s), cx);
            assert_eq!(key_rules::keys_of(&dialog.draft.keys, A::Go).len(), 2);
            assert!(key_rules::keys_of(&dialog.draft.keys, A::FadeAll).is_empty());
            assert!(key_rules::keys_of(&dialog.draft.keys, A::StopAll).is_empty(), "reserved");
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "shortcut-Go-changed") && found(window, "shortcut-Go-reset"));
        assert!(found(window, "shortcut-FadeAll-changed"));
        assert!(found(window, "settings-changed-keys"));
    })
    .unwrap();
    window
        .update(cx, |dialog, _, cx| {
            assert!(dialog.fields.keys.notes[&A::Go].displaced.len() == 1);
            assert!(dialog.fields.keys.notes[&A::StopAll].fixed.is_some());
            dialog.fields.keys.filter = keys_tab::Filter::Changed;
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "shortcut-Go-row"));
        assert!(!found(window, "shortcut-Panic-row"), "unchanged, filtered out");
        window.click("shortcut-Go-reset", cx);
        window.render_frame(cx);
        window.click("shortcuts-reset-all", cx);
    })
    .unwrap();
    window.update(cx, |dialog, _, _| assert_eq!(dialog.draft.keys, jq_core::keys::default_keys())).unwrap();
}

/// A learned control is removed at once (the settings as the backend has them, without it); "Learn" needs a MIDI
/// input and asks the backend to learn for its action.
#[gpui_kit::test]
fn learns_and_removes_midi_controls(cx: &mut TestAppContext) {
    let (window, rx) = keys_dialog(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "shortcut-Go-unbind"), "a learned control");
        assert!(found(window, "shortcut-TogglePauseCue-learn"), "on the selected cue too");
        assert!(!found(window, "shortcut-FocusGoto-learn"), "keys only");
        window.click("shortcut-Go-unbind", cx);
        // Without a MIDI input, learning is disabled.
        window.click("shortcut-StopAll-learn", cx);
    })
    .unwrap();
    let requests: Vec<Request> = rx.try_iter().collect();
    let [Request::SetSettings(settings, _)] = &requests[..] else {
        panic!("only the removal: {} requests", requests.len());
    };
    assert!(settings.midi.is_empty());
    window
        .update(cx, |dialog, _, cx| {
            dialog.store.update(cx, |store, _| {
                if let Some(show) = store.show.as_mut() {
                    show.view.settings.midi_in = Some("Pad".into());
                }
            });
            dialog.draft.midi_in = Some("Pad".into());
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("shortcut-StopAll-learn", cx);
    })
    .unwrap();
    let learned = rx.try_iter().any(|request| {
        matches!(
            request,
            Request::MidiLearn(
                Some(jq_backend::session::LearnTarget::Action {
                    action: jq_core::keys::ControlAction::StopAll
                }),
                _
            )
        )
    });
    assert!(learned);
}

/// Scrolled down, the table head sticks to the top of the scroll area; at the top, only the head in the table shows.
#[gpui_kit::test]
fn the_table_head_sticks_to_the_top(cx: &mut TestAppContext) {
    let (window, _rx) = keys_dialog(cx);
    let scroll_to = |window: WindowHandle<SettingsDialog>, cx: &mut TestAppContext, y: f32| {
        window
            .update(cx, |dialog, _, cx| {
                dialog.scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-y)));
                cx.notify();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            // The places are measured in one frame and used in the next.
            window.render_frame(cx);
            window.refresh();
            window.render_frame(cx);
            found(window, "shortcuts-stuck-head")
        })
        .unwrap()
    };
    assert!(!scroll_to(window, cx, 0.0));
    assert!(scroll_to(window, cx, 400.0));
    assert!(!scroll_to(window, cx, 0.0));
}

/// An address's button puts its URL on the clipboard and shows a check for a moment.
#[gpui_kit::test]
fn copies_the_remote_address(cx: &mut TestAppContext) {
    use std::sync::Arc;
    let (window, _rx) = dialog(cx, Some(SettingsTab::Remote));
    let url = "http://10.0.0.2:8080".to_owned();
    window
        .update(cx, |dialog, _, cx| {
            let remote = &mut dialog.fields.remote;
            // As if the server were off (nothing asked again) but had found an address.
            remote.asked = Some(None);
            remote.addresses = vec![remote_tab::Address {
                url: url.clone(),
                interface: "Ethernet".into(),
                qr: Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, Vec::new())),
            }];
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(gpui_kit::ElementId::Name(format!("remote-copy-{url}").into()), cx);
    })
    .unwrap();
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(url.clone()));
    let copied = |cx: &mut TestAppContext| {
        window.read_with(cx, |dialog, _| dialog.fields.remote.copied.clone()).unwrap()
    };
    assert_eq!(copied(cx), Some(url));
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(copied(cx), None, "the check goes again");
}

/// A request is let in from its row and a device removed from its row, both at once; the port is typed into the
/// draft; a server that should listen but does not marks the tab.
#[gpui_kit::test]
fn lets_remote_devices_in_and_removes_them(cx: &mut TestAppContext) {
    use jq_backend::remote::{Registry, protocol::Role};
    crate::theme::init_test(cx);
    let registry = Registry::new(Vec::new(), |_| {}, |_| {}, |_| {});
    let (_, lookup) = registry.join("Tablet", Some("10.0.0.5".into())).unwrap();
    let id = lookup.id;
    let shown = registry.clone();
    let show = Some(ShowModel::new(View::default()));
    let (store, _rx) = crate::testing::store_with(show, |store| store.with_registry(shown), cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store.clone(), WeakEntity::new_invalid(), Some(SettingsTab::Remote), window, cx)
    });
    // Only the device's row, so it is in view.
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| search.set_value("Tablet", window, cx));
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "setting-Tablet"), "the request");
        window.click(gpui_kit::ElementId::Name(format!("remote-view-{id}").into()), cx);
    })
    .unwrap();
    assert_eq!(registry.status().clients[0].role, Role::View);
    store.update(cx, |store, cx| {
        store.remote = registry.status();
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, &format!("remote-role-{id}")), "now a device with its role");
        window.click(gpui_kit::ElementId::Name(format!("remote-remove-{id}").into()), cx);
    })
    .unwrap();
    assert!(registry.status().clients.is_empty());
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| search.set_value("", window, cx))
        })
        .unwrap();

    type_into(window, cx, |dialog| dialog.fields.remote.port.clone(), "9000");
    window.update(cx, |dialog, _, _| assert_eq!(dialog.draft.remote.port, 9000)).unwrap();

    store.update(cx, |store, cx| {
        store.remote.error = Some(jq_core::Notice::RemoteJoinRequest { name: "x".into() });
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-problem-remote"));
    })
    .unwrap();
}

/// The libraries tab lists the bundled libraries with their badge; switching one off applies at once (not with
/// "Apply"); "New library" makes one of the operator's own, listed as such, and opens it to edit.
#[gpui_kit::test]
fn lists_switches_and_makes_libraries(cx: &mut TestAppContext) {
    let libraries = crate::testing::libraries();
    let shown = libraries.clone();
    let show = Some(ShowModel::new(View::default()));
    let (store, _rx) = crate::testing::store_with(show, |store| store.with_libraries(shown), cx);
    let opened = store.clone();
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(opened, WeakEntity::new_invalid(), Some(SettingsTab::Library), window, cx)
    });
    let editor = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = editor.clone();
    cx.update(|cx| {
        cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
            if let crate::store::StoreEvent::OpenDialog(crate::dialogs::DialogKind::LibraryEditor(id)) = event
            {
                seen.set(Some(*id));
            }
        })
        .detach()
    });
    let first = libraries.view().libraries[0].id.unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "library-offer-0"));
        window.click("library-offer-0-row", cx);
        window.click("library-new", cx);
        window.render_frame(cx);
    })
    .unwrap();
    let view = libraries.view();
    assert!(!view.libraries.iter().find(|library| library.id == Some(first)).unwrap().enabled);
    let own = view.libraries.iter().find(|library| library.own).expect("an own library");
    assert_eq!(editor.get(), own.id, "opened to edit");
}

/// Two libraries named alike are two rows with ids of their own: with an accessibility client connected (the system's
/// file picker connects one on Windows), equal ids are a duplicate node, which ends a debug build.
#[gpui_kit::test]
fn libraries_named_alike_have_rows_of_their_own(cx: &mut TestAppContext) {
    let libraries = crate::testing::libraries();
    for _ in 0..2 {
        let name = jq_library::Text([("en".to_owned(), "My presets".to_owned())].into());
        libraries.create(name, String::new()).unwrap();
    }
    let shown = libraries.clone();
    let show = Some(ShowModel::new(View::default()));
    let (store, _rx) = crate::testing::store_with(show, |store| store.with_libraries(shown), cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(SettingsTab::Library), window, cx)
    });
    let mut vcx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    vcx.simulate_accessibility_activation();
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    assert!(vcx.update(|window, _| window.is_a11y_active()));
}

/// "New library" adds a row above the "Add" rows; the area scrolls by as much, so the button stays under the pointer.
#[gpui_kit::test]
fn a_new_library_leaves_the_button_in_place(cx: &mut TestAppContext) {
    let libraries = crate::testing::libraries();
    let shown = libraries.clone();
    let show = Some(ShowModel::new(View::default()));
    let (store, _rx) = crate::testing::store_with(show, |store| store.with_libraries(shown), cx);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(SettingsTab::Library), window, cx)
    });
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    window.update(cx, |dialog, _, _| dialog.scroll.set_offset(point(px(0.0), px(-10_000.0)))).unwrap();
    let at = |window: &mut Window| window.find("library-new").bounds().origin.y;
    let before = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let before = at(window);
            window.click("library-new", cx);
            before
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(at(window), before);
    })
    .unwrap();
    assert_eq!(libraries.view().libraries.iter().filter(|library| library.own).count(), 1);
}

/// A number still being typed is applied with the rest; a setting changed while the answer is awaited stays changed.
#[gpui_kit::test]
fn applies_what_is_being_typed_and_keeps_later_edits(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, Some(SettingsTab::Show));
    window.update(cx, |dialog, _, _| dialog.draft.wheel = jq_core::WheelMode::Playhead).unwrap();
    crate::testing::type_into_field(window, &format!("{} (s)", t!("action.fade_all")), "4", cx);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = sent(&rx);
    let [settings] = &sent[..] else { panic!("one change: {sent:?}") };
    assert_eq!((settings.fade_all, settings.wheel), (4.0, jq_core::WheelMode::Playhead));
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.panic_fade = 1.5;
            dialog.settle(Some((settings.clone(), settings)), Some(settings), cx);
            assert_eq!((dialog.draft.fade_all, dialog.draft.panic_fade), (4.0, 1.5));
            let state = dialog.draft_state(cx);
            assert!(state.dirty && !state.saving);
        })
        .unwrap();
}

/// Where 0 switches a time off, the field shows the word for it instead of the number: after typing 0 and after
/// emptying it.
#[gpui_kit::test]
fn a_time_switched_off_says_so(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, Some(SettingsTab::Show));
    let name = format!("{} (s)", t!("settings.problem.go_lockout"));
    for (typed, lockout, shown) in [("2", 2.0, "2"), ("0", 0.0, ""), ("3", 3.0, "3"), ("", 0.0, "")] {
        crate::testing::type_into_field(window, &name, typed, cx);
        cx.update_window(window.into(), |_, window, cx| {
            if typed.is_empty() {
                // Typing nothing left the old text selected.
                window.dispatch_keystroke(gpui_kit::Keystroke::parse("backspace").unwrap(), cx);
            }
            window.blur(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |dialog, _, cx| {
                assert_eq!(dialog.draft.go_lockout, lockout, "typed {typed:?}");
                let (text, placeholder) = dialog.fields.seconds[2].read(cx).shown_text(cx);
                assert_eq!((text.as_ref(), placeholder), (shown, t!("common.off").into()), "typed {typed:?}");
            })
            .unwrap();
    }
}

/// The frame rate is an edit of the show, made at once; the output is part of the draft, and the test signal follows it
/// until it is pressed again, something else ends it, or the dialog goes.
#[gpui_kit::test]
fn sets_and_tests_the_timecode(cx: &mut TestAppContext) {
    use jq_core::LtcOut;
    let (window, rx) = dialog_with(cx, SettingsTab::Routing);
    let tests = |rx: &Receiver<Request>| -> Vec<Option<LtcOut>> {
        let tests = rx.try_iter().filter_map(|request| match request {
            Request::TestTimecode(out) => Some(out),
            _ => None,
        });
        tests.collect()
    };
    let press = |cx: &mut TestAppContext| {
        // Below the matrix.
        let end = gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-10_000.0));
        window.update(cx, |dialog, _, _| dialog.scroll.set_offset(end)).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            window.click("timecode-test", cx);
        })
        .unwrap();
        tests(&rx)
    };
    let set = |channel: Option<usize>, cx: &mut TestAppContext| {
        window
            .update(cx, |dialog, _, cx| {
                dialog.draft.ltc.channel = channel;
                cx.notify();
            })
            .unwrap();
        tests(&rx)
    };
    let tell = |cue: Option<Option<jq_show::CueId>>, cx: &mut TestAppContext| {
        let store = window.update(cx, |dialog, _, _| dialog.store.clone()).unwrap();
        store.update(cx, |store, cx| {
            store.state.timecode =
                cue.map(|cue| jq_core::TimecodeState { cue, frame: 0.0, per_sec: 25.0, sends: true });
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    };
    let out = |channel| LtcOut { channel: Some(channel), ..LtcOut::default() };
    assert_eq!(press(cx), [], "no output yet");
    assert_eq!(set(Some(2), cx), [], "nothing is tested");
    assert_eq!(press(cx), [Some(out(2))]);
    assert_eq!(set(Some(1), cx), [Some(out(1))], "goes along");
    assert_eq!(press(cx), [None], "pressed again");
    assert_eq!(press(cx), [Some(out(1))]);
    tell(Some(None), cx);
    tell(Some(Some(jq_show::CueId::new())), cx);
    assert_eq!(set(Some(2), cx), [], "the cue has ended it");
    assert_eq!(press(cx), [], "a cue sends");
    tell(None, cx);
    assert_eq!(press(cx), [Some(out(2))]);
    assert_eq!(set(None, cx), [None], "without an output");
    set(Some(2), cx);
    assert_eq!(press(cx), [Some(out(2))]);
    window
        .update(cx, |dialog, _, _| {
            assert_eq!(dialog.changes(), [(SettingsTab::Routing, 1)]);
        })
        .unwrap();
    window.update(cx, |_, window, _| window.remove_window()).unwrap();
    assert_eq!(tests(&rx), [None], "gone with the dialog");
}

/// Applying another language leaves the dialog open: its fields' names and placeholders follow, in every tab.
#[gpui_kit::test]
fn the_fields_follow_the_language(cx: &mut TestAppContext) {
    // Without the show thread, so that nothing waits for the lists of devices that are asked for.
    let (store, _) = crate::testing::store_of(View::default(), cx);
    for &tab in GROUPS.iter().flat_map(|(_, tabs)| *tabs) {
        crate::i18n::testing::follows_the_language(cx, |window, cx| {
            SettingsDialog::new(store.clone(), WeakEntity::new_invalid(), Some(tab), window, cx)
        });
    }
}

struct Host(Entity<DialogHost>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// The dialog of the inputs, opened from the settings, leads back to them: they stay open with their draft and go to the
/// patch.
#[gpui_kit::test]
fn open_settings_go_to_the_tab_asked_for(cx: &mut TestAppContext) {
    use crate::dialogs::{DialogKind, inputs::InputsDialog, open};
    let (store, _) = crate::testing::store_of(View::default(), cx);
    let window = cx.add_window(|_, _| DialogHost::default());
    let host = window.root(cx).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        open(DialogKind::Settings(None), &store, &host, window, cx);
        let settings = host.read(cx).find::<SettingsDialog>().unwrap();
        settings.update(cx, |dialog, _| dialog.draft.fade_all = 9.0);
        open(DialogKind::Inputs, &store, &host, window, cx);
        assert!(host.read(cx).shows::<InputsDialog>());
        open(DialogKind::Settings(Some(SettingsTab::Inputs)), &store, &host, window, cx);
        assert_eq!(host.read(cx).find::<SettingsDialog>().as_ref(), Some(&settings));
        let dialog = settings.read(cx);
        assert_eq!((dialog.tab, dialog.draft.fade_all), (SettingsTab::Inputs, 9.0));
        // Opened without a tab they stay where they are.
        open(DialogKind::Settings(None), &store, &host, window, cx);
        assert_eq!(settings.read(cx).tab, SettingsTab::Inputs);
    })
    .unwrap();
}

/// After a press inside the dialog that no control takes the focus with, Ctrl+F still puts the focus into the search
/// field, with its text selected to be typed over.
#[gpui_kit::test]
fn ctrl_f_finds_the_search_after_a_press_in_the_dialog(cx: &mut TestAppContext) {
    let (store, _rx) = crate::testing::store_of(View::default(), cx);
    let window = cx.add_window(|_, cx| Host(cx.new(|_| DialogHost::default())));
    let view = window
        .update(cx, |main, window, cx| {
            let host = main.0.downgrade();
            let view = cx.new(|cx| SettingsDialog::new(store, host, None, window, cx));
            main.0.update(cx, |host, cx| host.open(view.clone(), window, cx));
            view
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |_, window, cx| {
            view.update(cx, |dialog, cx| {
                dialog.search.update(cx, |search, cx| search.set_value("cache", window, cx));
            });
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        // The footer's status text, beside the buttons.
        let height = window.find("settings-dialog").bounds().size.height;
        window.click_at("settings-dialog", gpui_kit::point(px(24.0), height - px(20.0)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    let focused = |cx: &mut TestAppContext| {
        window.update(cx, |_, window, cx| view.read(cx).search.focus_handle(cx).is_focused(window)).unwrap()
    };
    assert!(!focused(cx));
    cx.simulate_keystrokes(window.into(), "ctrl-f");
    assert!(focused(cx), "Ctrl+F focuses the search");
    let selected = cx.update(|cx| view.read(cx).search.read(cx).selected_range());
    assert_eq!(selected, 0.."cache".len(), "its text selected");
    // Enter leaves the field and keeps the search, Ctrl+F comes back to it; so does Esc. Enter as the platform sends
    // it, without a character (a simulated keystroke types a newline, which would replace the selected text).
    cx.update_window(window.into(), |_, window, cx| {
        let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
        let down = gpui_kit::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false };
        window.dispatch_event(gpui_kit::PlatformInput::KeyDown(down), cx);
    })
    .unwrap();
    assert!(!focused(cx), "Enter leaves the field");
    assert_eq!(cx.update(|cx| view.read(cx).query(cx)), "cache", "and keeps the search");
    cx.simulate_keystrokes(window.into(), "ctrl-f");
    assert!(focused(cx), "Ctrl+F after Enter");
    window.update(cx, |_, window, cx| view.update(cx, |dialog, cx| dialog.escape(window, cx))).unwrap();
    assert!(!focused(cx), "Esc leaves the field");
    cx.simulate_keystrokes(window.into(), "ctrl-f");
    assert!(focused(cx), "Ctrl+F after Esc");
}

/// The clear button shows with a query: it clears it and leaves the focus in the field.
#[gpui_kit::test]
fn the_clear_button_empties_the_search(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, None);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!found(window, "settings-search-clear"), "nothing to clear");
    })
    .unwrap();
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| search.set_value("cache", window, cx));
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("settings-search-clear", cx);
        window.render_frame(cx);
    })
    .unwrap();
    window
        .update(cx, |dialog, window, cx| {
            assert!(dialog.query(cx).is_empty(), "the search is cleared");
            assert!(dialog.search.focus_handle(cx).is_focused(window), "the field has the focus");
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!found(window, "settings-search-clear"), "gone with the query");
    })
    .unwrap();
}

/// A primary chosen from the search shows in the address field at once, though the field has the focus.
#[gpui_kit::test]
fn a_found_primary_shows_in_the_focused_field(cx: &mut TestAppContext) {
    use jq_backend::redundancy::Found;
    use jq_core::RedundancyRole;
    let (store, _sent) = crate::testing::store_of(View::default(), cx);
    store.update(cx, |store, _| {
        let mut state = (*store.state.redundancy).clone();
        (state.role, state.settings.role) = (RedundancyRole::Backup, RedundancyRole::Backup);
        store.state.redundancy = std::sync::Arc::new(state);
    });
    let tab = Some(SettingsTab::Redundancy);
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store.clone(), WeakEntity::new_invalid(), tab, window, cx)
    });
    crate::testing::type_into_field(window, &t!("redundancy.tab.primary_address"), "10.0", cx);
    crate::testing::click(window, "redundancy-search", cx);
    let found = Found {
        machine: "m".into(),
        name: "FOH-1".into(),
        address: "192.168.10.2".parse().unwrap(),
        port: 50_000,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    store.update(cx, |store, cx| {
        let mut state = (*store.state.redundancy).clone();
        state.found = vec![found];
        store.state.redundancy = std::sync::Arc::new(state);
        cx.notify();
    });
    crate::testing::click(window, ("redundancy-found", 0usize), cx);
    window
        .update(cx, |dialog, window, cx| {
            let field = &dialog.fields.redundancy.address;
            assert!(field.focus_handle(cx).is_focused(window), "the field kept the focus");
            assert_eq!(field.read(cx).value().as_ref(), "192.168.10.2");
            assert_eq!(dialog.draft.redundancy.address.as_deref(), Some("192.168.10.2"));
        })
        .unwrap();
}

/// Without a show all tabs are there but those that set something of one, and what is changed is sent. A show that opens
/// meanwhile brings its own settings, over which what was changed stays.
#[gpui_kit::test]
fn without_a_show_the_settings_of_the_computer_are_set(cx: &mut TestAppContext) {
    let (store, rx) = crate::testing::store_with(
        None,
        |store| store.with_settings(LocalSettings { fade_all: 2.0, ..LocalSettings::default() }),
        cx,
    );
    let of = store.clone();
    let window =
        cx.add_window(|window, cx| SettingsDialog::new(of, WeakEntity::new_invalid(), None, window, cx));
    for tab in SettingsTab::all() {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let id = format!("settings-tab-{}", tab.key());
            assert_eq!(found(window, &id), !tab.needs_show(), "{tab:?}");
            if !tab.needs_show() {
                window.click(gpui_kit::ElementId::Name(id.into()), cx);
                window.render_frame(cx);
                assert!(found(window, &format!("settings-panel-{}", tab.key())), "{tab:?}");
            }
        })
        .unwrap();
    }
    window
        .update(cx, |dialog, window, cx| {
            dialog.open_tab(SettingsTab::Routing, window, cx);
            assert_eq!(dialog.tab, SettingsTab::Redundancy, "not there");
            assert_eq!(dialog.draft.fade_all, 2.0);
            dialog.draft.fade_all = 7.5;
            cx.notify();
        })
        .unwrap();
    crate::testing::click(window, "dialog-apply", cx);
    let request = rx.try_iter().find_map(|request| match request {
        Request::SetGeneralSettings(settings, reply) => Some((settings.fade_all, reply)),
        _ => None,
    });
    let (fade_all, reply) = request.expect("sent");
    assert_eq!(fade_all, 7.5);
    reply.send(Ok(3)).unwrap();
    cx.run_until_parked();
    window
        .update(cx, |dialog, _, cx| {
            assert!(!dialog.saving && dialog.changes().is_empty());
            dialog.draft.end_warning = 3.0;
            cx.notify();
        })
        .unwrap();

    let mut view = View::default();
    view.settings.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
    view.settings.fade_all = 9.0;
    store.update(cx, |store, cx| {
        store.set_show(Some(ShowModel::new(view)), cx);
        cx.notify();
    });
    cx.run_until_parked();
    window
        .update(cx, |dialog, _, _| {
            assert_eq!((dialog.draft.fade_all, dialog.draft.end_warning), (9.0, 3.0));
            assert_eq!(dialog.draft.osc_hosts.len(), 1);
            assert_eq!(dialog.changes(), [(SettingsTab::Show, 1)]);
        })
        .unwrap();
    crate::testing::click(window, "dialog-apply", cx);
    assert!(rx.try_iter().any(|request| matches!(request, Request::SetSettings(..))));
}

/// Refused because cues run, the program asks whether to stop them: "Cancel" sends nothing more and keeps the draft, the
/// other answer sends the settings again, to be set with a stop.
#[gpui_kit::test]
fn asks_to_stop_cues_for_another_device(cx: &mut TestAppContext) {
    use crate::store::Asked;

    let (window, rx) = dialog(cx, None);
    // A show thread whose cues run (every request needs its answer, or the test would wait for it).
    let (tells, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for request in rx {
            let (stops, settings, reply) = match request {
                Request::SetSettings(settings, reply) => (false, settings, reply),
                Request::StopAndSetSettings(settings, reply) => (true, settings, reply),
                _ => continue,
            };
            let _ = tells.send((stops, settings.buffer_frames));
            let _ = reply.send(if stops { Ok(1) } else { Err(AppError::AudioDeviceBusy.into()) });
        }
    });
    let store = window.update(cx, |dialog, _, _| dialog.store.clone()).unwrap();
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.buffer_frames = Some(256);
            cx.notify();
        })
        .unwrap();
    for stops in [false, true] {
        crate::testing::click(window, "dialog-apply", cx);
        cx.run_until_parked();
        assert_eq!(told.try_iter().collect::<Vec<_>>(), [(false, Some(256))]);
        let asked = store.update(cx, |store, _| std::mem::take(&mut store.asked));
        let [Asked::Question(ask, answer)] = &asked[..] else { panic!("asked once") };
        assert!(ask.answers[0].focus && ask.escape == Some(0), "Enter and Esc stop nothing");
        answer.try_send(usize::from(stops)).unwrap();
        cx.run_until_parked();
        let again: Vec<_> = told.try_iter().collect();
        assert_eq!(again, if stops { vec![(true, Some(256))] } else { Vec::new() });
        // (Set, the dialog waits for the show as it is then.)
        let (saving, buffer_frames) =
            window.update(cx, |dialog, _, _| (dialog.saving, dialog.draft.buffer_frames)).unwrap();
        assert_eq!((saving, buffer_frames), (stops, Some(256)));
    }
}
