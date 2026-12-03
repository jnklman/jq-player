//! The media folder (`app/src/lib/media.ts`): which files are missing, and the footer's actions on the folder.

use std::path::PathBuf;

use gpui_kit::{App, Entity, PathPromptOptions};
use jq_backend::backend::Request;
use jq_backend::error::AppError;
use jq_show::CueKind;

use crate::i18n::t;
use crate::layout::Mode;
use crate::model::ShowModel;
use crate::store::Store;

/// The stored paths of the files that are missing, each once (`missingMediaFiles`): a sound cue's file and the
/// files of a playlist's items.
pub fn missing_files(show: &ShowModel) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut add = |file: &str| {
        if !files.iter().any(|known| known == file) {
            files.push(file.to_owned());
        }
    };
    for cue in show.all_cues() {
        let Some(info) = show.info(cue.id) else {
            continue;
        };
        match &cue.kind {
            CueKind::Sound(sound) if info.missing => add(&sound.file),
            CueKind::Playlist(playlist) => {
                for (item, _) in playlist
                    .items
                    .iter()
                    .zip(info.missing_items.iter().chain(std::iter::repeat(&false)))
                    .filter(|(_, missing)| **missing)
                {
                    add(&item.file);
                }
            }
            _ => {}
        }
    }
    files
}

/// Whether the media folder can be changed now (`canChangeMediaFolder`): not while cues run or wait, files are
/// copied or searched for, or a recovery is undecided; only in edit mode.
pub fn can_change_folder(store: &Store) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    let state = &store.state;
    show.mode() == Mode::Edit
        && show.view.recovery.is_none()
        && !state.searching
        && state.imports.is_empty()
        && state.active.is_empty()
        && state.waiting.is_empty()
        && state.gaps.is_empty()
}

/// The files being copied in, overall: how many and their mean progress in percent (`copying`).
pub fn copying(store: &Store) -> Option<(usize, u32)> {
    let imports = &store.state.imports;
    if imports.is_empty() {
        return None;
    }
    let progress = imports.iter().map(|copy| copy.progress).sum::<f64>() / imports.len() as f64;
    Some((imports.len(), (progress * 100.0).round() as u32))
}

/// Asks for another media folder with the system's folder picker and stores it in the show (`chooseMediaFolder`).
/// The picker cannot be told where to start.
pub fn choose_folder(store: &Entity<Store>, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(t!("media.choose_folder").into()),
    });
    let store = store.clone();
    cx.spawn(async move |cx| match chosen.await {
        Ok(Ok(Some(paths))) => {
            if let Some(dir) = paths.into_iter().next() {
                store.update(cx, |store, cx| store.send(|reply| Request::SetMediaDir(dir, reply), cx));
            }
        }
        Ok(Ok(None)) | Err(_) => {}
        Ok(Err(e)) => store.update(cx, |store, cx| store.fail_text(e.to_string(), cx)),
    })
    .detach();
}

/// Looks at the media files again (`rescanMedia`).
pub fn rescan(store: &Entity<Store>, cx: &mut App) {
    store.read(cx).send(Request::RescanMedia, cx);
}

/// Opens the media folder in the system's file manager (`openMediaDir`); a missing folder is an error notice.
pub fn open_folder(store: &Entity<Store>, cx: &mut App) {
    let Some(dir) = store.read(cx).show.as_ref().map(|show| PathBuf::from(&show.view.media_dir)) else {
        return;
    };
    if dir.is_dir() {
        cx.open_with_system(&dir);
    } else {
        let error = AppError::MediaDirNotFound { path: dir.display().to_string() }.into();
        store.update(cx, |store, cx| store.fail(&error, cx));
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{Cue, PlaylistCue, Show, SoundCue};

    use super::*;
    use crate::model::{CueInfo, Import, View};

    fn sound(file: &str) -> Cue {
        Cue::new(CueKind::Sound(SoundCue::new(file)))
    }

    fn missing() -> CueInfo {
        CueInfo { missing: true, ..CueInfo::default() }
    }

    #[test]
    fn each_missing_path_counts_once_with_playlist_items() {
        let (one, two, here) = (sound("a.wav"), sound("a.wav"), sound("here.wav"));
        let files = ["x.wav", "y.wav", "a.wav"].map(String::from).to_vec();
        let list = Cue::new(CueKind::Playlist(PlaylistCue::new(files)));
        let mut view = View {
            show: Show { cues: vec![one.clone(), two.clone(), here, list.clone()], ..Show::default() },
            ..View::default()
        };
        view.cue_info.insert(one.id, missing());
        view.cue_info.insert(two.id, missing());
        view.cue_info
            .insert(list.id, CueInfo { missing_items: vec![false, true, true], ..CueInfo::default() });
        let show = ShowModel::new(view);
        assert_eq!(missing_files(&show), ["a.wav", "y.wav"]);
    }

    #[test]
    fn copying_is_the_mean_progress() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut store = Store::new(jq_backend::channel::Backend::new(tx), None);
        assert_eq!(copying(&store), None);
        store.state.imports =
            vec![Import { file: "a".into(), progress: 0.25 }, Import { file: "b".into(), progress: 0.5 }];
        assert_eq!(copying(&store), Some((2, 38)));
    }
}
