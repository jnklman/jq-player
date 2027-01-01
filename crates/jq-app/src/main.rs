//! jQ Player (GPUI through gpui-kit). It runs the show thread (`jq-backend`) in the same process, renders its
//! `show`/`state` events and sends requests; it holds no show state of its own.
//!
//! Usage: `jq-player [show file]`.

// A release build is a window program on Windows: no console window opens with it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// GPUI's derives (`#[derive(IntoElement)]`) name the crate `gpui`; gpui-kit's documented alias.
extern crate gpui_kit as gpui;

mod assets;
mod attention;
mod audio_setup;
mod board;
mod bridge;
mod commands;
mod control;
mod cue;
mod cue_picker;
mod curve;
mod dialogs;
mod draft_history;
mod effects;
mod errors;
mod fader;
mod footer;
mod format;
mod header;
mod i18n;
mod input;
mod key_labels;
mod keys;
mod layout;
mod library;
mod live_inputs;
mod main_window;
mod media;
mod meters;
mod midi;
mod model;
mod no_focus;
mod not_answering;
mod notices;
mod options;
mod own_cues;
mod panel_windows;
mod panels;
mod panes;
mod paths;
mod pick;
mod preset_draft;
mod problems;
mod redundancy;
mod rich_text;
mod root;
mod running;
mod selection;
mod show_settings;
mod shows;
mod single_instance;
mod sound_times;
mod stopwatches;
mod store;
#[cfg(test)]
mod testing;
mod theme;
mod timecode;
mod triggers;
mod update;
mod waveform;
mod welcome;
mod widgets;
mod window_base;
mod workspace;

use gpui_kit::prelude::*;
use gpui_kit::{App, TitlebarOptions, WindowDecorations, WindowOptions};

use root::{Root, with_main};

/// The program's identity for the system: the Linux desktop entry's name (`jq-player.desktop`, the window's app id) and
/// the Windows AppUserModelID; the Tauri builds' identifier.
pub const APP_ID: &str = "jq-player";

fn main() {
    // A program the updater started again waits until the one it replaces has ended.
    update::wait_for_previous();
    paths::prepare();
    // A program already running takes this start's files and comes to the front; this start ends.
    let forwards = match single_instance::claim(&single_instance::Forwarded::this_start()) {
        single_instance::Claim::First(forwards) => Some(forwards),
        single_instance::Claim::Forwarded => return,
        single_instance::Claim::Unreachable(error) => {
            eprintln!("jQ Player is already running but does not answer: {error}");
            let config = paths::config_dir();
            not_answering::tell(&jq_backend::backend::settings_file(config.as_deref()));
            std::process::exit(1);
        }
        single_instance::Claim::Alone(error) => {
            eprintln!("could not check for another running jQ Player: {error}");
            None
        }
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let started = bridge::start(jq_backend::startup::show_arg(std::env::args_os().skip(1), &cwd));
    let library = jq_backend::startup::library_arg(std::env::args_os().skip(1), &cwd);
    gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        // Windows: the AppUserModelID the installers give the shortcuts, so the taskbar groups them with the window.
        cx.set_app_identity(APP_ID, "jQ Player");
        gpui_kit::init(cx);
        // Rendered previews of remote devices are only for this run.
        let previews = started.previews.clone();
        cx.on_app_quit(move |_| {
            previews.clear();
            // The show thread ends with the process, without closing its inputs.
            jq_audio::release_programs();
            async {}
        })
        .detach();
        panel_windows::find_overlays(cx);
        keys::bind_overlay_keys(cx);
        key_labels::init(cx);
        jq_core::keys::set_layout(key_labels::label);
        theme::load_fonts(cx);
        theme::style_components(cx);
        let place = started.config.as_ref().map(|dir| dir.join(main_window::FILE));
        // Where it was last time, else in the middle of the main screen.
        let bounds = main_window::initial(place.as_deref(), cx);
        // Shown at once, a maximized window would show at its normal size first and then grow; hidden, it is
        // shown maximized when activated below (see `main_window::opens_hidden`).
        let hidden = main_window::opens_hidden(bounds);
        let options = WindowOptions {
            window_bounds: Some(bounds),
            show: !hidden,
            // No system title bar: the header is one.
            titlebar: Some(TitlebarOptions {
                title: Some("jQ Player".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: true,
            window_min_size: Some(main_window::min_size(&panel_windows::screens(cx))),
            app_id: Some(APP_ID.into()),
            ..Default::default()
        };
        // The window opens on a later turn of the loop; without it there is nothing to show, so the app ends.
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            if hidden {
                window.activate_window();
            }
            cx.new(|cx| Root::new(started, library, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("could not open the window: {error:#}");
                cx.update(|cx| cx.quit());
                return;
            }
            // Later starts, once the window is there to take them.
            if let Some(forwards) = forwards {
                while let Ok(forwarded) = forwards.recv().await {
                    cx.update(|cx| with_main(cx, |view, window, cx| view.forwarded(forwarded, window, cx)));
                }
            }
        })
        .detach();
        // The main window closes itself on Windows (its close button is the system's caption button): then the app
        // ends. A panel window closing leaves it running.
        cx.on_window_closed(|cx, closed| {
            if panel_windows::main_window(cx).is_none_or(|main| main.window_id() == closed) {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    jq_audio::end_despite_stuck_threads();
}
