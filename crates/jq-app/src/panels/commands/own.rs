//! The commands that only the UI can do ([`Ui`]): they go the way of the keys, buttons and menus that do the same.

use gpui_kit::{App, Entity, Window};
use jq_core::command::{NewCue, Ui};
use jq_core::keys::ControlAction;
use jq_show::CueId;

use crate::commands::{self, Add, Files};
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::keys::Key;
use crate::layout::Placement;
use crate::panels::PanelId;
use crate::store::{Store, StoreEvent};
use crate::window_base::run_own;

/// Does `ui`, to `cues` where it is about some.
pub fn run(ui: Ui, cues: &[CueId], store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    let dialog = |kind: DialogKind, cx: &mut App| store.update(cx, |store, cx| store.open_dialog(kind, cx));
    match ui {
        Ui::Select => store.update(cx, |store, cx| commands::select_cues(store, cues, cx)),
        Ui::SelectAll => store.update(cx, |store, cx| {
            // Not from the soundboard, which has the selection then.
            store.select(None, cx);
            commands::select_every_cue(store, cx);
        }),
        Ui::SelectNone => store.update(cx, |store, cx| store.select(None, cx)),
        Ui::Deselect => store.update(cx, |store, cx| {
            for cue in cues {
                if store.selected().contains(cue) {
                    store.toggle_selected(*cue, cx);
                }
            }
        }),
        Ui::SelectTargets => store.update(cx, |store, cx| {
            let mut targets: Vec<CueId> = Vec::new();
            if let Some(show) = &store.show {
                for target in cues.iter().flat_map(|cue| commands::targets_of(show, *cue)) {
                    if !targets.contains(&target) {
                        targets.push(target);
                    }
                }
            }
            commands::select_cues(store, &targets, cx);
        }),
        Ui::Add(cue, at) => {
            let place = match at {
                Some(at) => Some(commands::place_in(at.group, at.index)),
                None => commands::place_after_selection(store.read(cx)),
            };
            let Some(place) = place else { return };
            let files = |files, cx: &mut App| commands::add_files_at(store, files, place, window, cx);
            let add = match cue {
                NewCue::Sounds => return files(Files::Sounds, cx),
                NewCue::Playlist => return files(Files::Playlist, cx),
                NewCue::Library => {
                    return store.update(cx, |store, cx| commands::open_library_at(store, place, cx));
                }
                NewCue::Control(kind) => Add::Control(kind),
                NewCue::Wait => Add::Wait,
                NewCue::Group => Add::Group,
                NewCue::Scene => Add::Scene,
                NewCue::GoTo => Add::GoTo,
                NewCue::Osc => Add::Osc,
                NewCue::Midi => Add::Midi,
                NewCue::Live => Add::Live,
                NewCue::Placeholder => Add::Placeholder,
            };
            store.update(cx, |store, cx| commands::add_at(store, add, place, cx));
        }
        Ui::File => {
            let cue = cues.first().and_then(|id| store.read(cx).show.as_ref()?.cue(*id)).cloned();
            if let Some(cue) = cue {
                commands::replace_sound_file(store, &cue, window, cx);
            }
        }
        Ui::Waveform => {
            if let Some(cue) = cues.first() {
                dialog(DialogKind::Waveform(*cue), cx);
            }
        }
        Ui::ItemFile(item) => {
            if let Some(cue) = cues.first() {
                commands::replace_playlist_file(store, *cue, item, window, cx);
            }
        }
        Ui::AddItems(index) => {
            if let Some(cue) = cues.first() {
                commands::add_to_playlist(store, *cue, index, window, cx);
            }
        }
        Ui::FullScreen => in_main(Key::Ui(ControlAction::FullScreen), cx),
        Ui::Panel(action, switch) => store.update(cx, |store, cx| {
            let panel = PanelId::ALL.into_iter().find(|id| id.toggle() == action);
            let shown = panel.is_some_and(|panel| store.layout.placement(panel) != Placement::Hidden);
            if switch.of(shown) != shown {
                run_own(store, action, cx);
            }
        }),
        Ui::Groups(open) => store.update(cx, |store, cx| store.open_all(open, cx)),
        Ui::Find => store.update(cx, |_, cx| cx.emit(StoreEvent::Find)),
        Ui::Settings => dialog(DialogKind::Settings(None), cx),
        Ui::Inputs => dialog(DialogKind::Inputs, cx),
        Ui::InputRouting => dialog(DialogKind::Settings(Some(SettingsTab::Inputs)), cx),
        Ui::OutputRouting => dialog(DialogKind::Settings(Some(SettingsTab::Routing)), cx),
        Ui::Busses => dialog(DialogKind::Busses, cx),
        Ui::Devices => dialog(DialogKind::Devices, cx),
        Ui::Stopwatches => dialog(DialogKind::Stopwatches, cx),
        Ui::New => in_main(Key::NewShow, cx),
        Ui::Open => in_main(Key::OpenShow, cx),
        Ui::Close => in_main(Key::CloseShow, cx),
        Ui::Clear => store.update(cx, |store, cx| {
            store.commands.clear();
            cx.notify();
        }),
        Ui::Save => in_main(Key::Save, cx),
        Ui::SaveAs => in_main(Key::SaveAs, cx),
    }
}

/// Runs a key of the main window once this window, which may be it, is done with the line.
fn in_main(key: Key, cx: &mut App) {
    cx.defer(move |cx| crate::root::run_in_main(key, cx));
}
