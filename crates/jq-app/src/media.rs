//! The media folder (`app/src/lib/media.ts`): which files are missing, the footer's actions on the folder, and picking
//! audio files (`pickAudio`, `importAudio`): files from outside the media folder are offered to be copied in, and
//! for names taken there each file gets its own choice ([`crate::dialogs::clash`]).
//!
//! The system's file picker (GPUI's `prompt_for_paths`) cannot be told which file types to offer nor where to start:
//! every file can be picked (the backend refuses what it cannot read), and the folder last picked from
//! (`set_audio_dir`, as the web UI keeps it) is stored but not used to start in.

use std::path::{Path, PathBuf};

use gpui_kit::{App, AsyncApp, Entity, PathPromptOptions, Task};
use jq_backend::backend::Request;
use jq_backend::error::AppError;
use jq_backend::session::{Import, OnClash, check_import};
use jq_show::CueKind;

use crate::dialogs::clash::{Choices, Clash};
use crate::dialogs::question::{Answer, Ask};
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

/// Picked audio files and how they are stored (`{ paths } & Import`).
pub struct Picked {
    pub paths: Vec<PathBuf>,
    pub import: Import,
}

/// The answer to "Copy files?".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyAnswer {
    Cancel,
    /// Linked by their absolute path.
    Link,
    Copy,
}

/// Whether `dir` is `root` or lies below it; separators (and on Windows paths the case) do not matter
/// (`isInsideDir`).
pub fn is_inside_dir(dir: &str, root: &str) -> bool {
    let drive =
        root.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && root.as_bytes().get(1) == Some(&b':');
    let windows = drive || root.contains('\\');
    let norm = |path: &str| {
        let slashed = path.replace('\\', "/");
        let slashed = slashed.trim_end_matches('/').to_owned();
        if windows { slashed.to_lowercase() } else { slashed }
    };
    let (dir, root) = (norm(dir), norm(root));
    dir == root || dir.starts_with(&format!("{root}/"))
}

/// What the copy question says about the files outside the media folder (`outsideText`).
pub fn outside_text(outside: usize, all: usize) -> String {
    if all == 1 {
        t!("media.outside_one")
    } else if outside == all {
        t!("media.outside_all", count = all)
    } else {
        t!("media.outside_some", count = outside, all = all)
    }
}

/// How picked files are stored once asked (the end of `importAudio`): `identical` paths use the file already there;
/// `chosen` is the answer per clashing file (`None`: cancelled; no clashes: empty). `None`: cancelled or every file
/// skipped.
pub fn decide(
    picked: Vec<PathBuf>,
    identical: Vec<PathBuf>,
    answer: CopyAnswer,
    chosen: Option<Choices>,
) -> Option<Picked> {
    match answer {
        CopyAnswer::Cancel => None,
        CopyAnswer::Link => {
            Some(Picked { paths: picked, import: Import { copy_outside: false, ..Import::default() } })
        }
        CopyAnswer::Copy => {
            let mut on_clash: Choices =
                identical.into_iter().map(|path| (path, OnClash::UseExisting)).collect();
            on_clash.extend(chosen?);
            let paths: Vec<PathBuf> =
                picked.into_iter().filter(|path| on_clash.get(path) != Some(&OnClash::Skip)).collect();
            (!paths.is_empty()).then_some(Picked { paths, import: Import { copy_outside: true, on_clash } })
        }
    }
}

/// Lets the operator pick audio files (`pickAudio`; with `multiple` false at most one) and prepares adding them
/// ([`import_audio`]). The folder picked from is stored (none for the media folder, so it follows another show).
/// `None`: cancelled or every file skipped.
pub fn pick_audio(store: &Entity<Store>, multiple: bool, cx: &mut App) -> Task<Option<Picked>> {
    let chosen =
        cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple, prompt: None });
    let store = store.clone();
    cx.spawn(async move |cx| {
        let picked = match chosen.await {
            Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
            Ok(Err(e)) => {
                store.update(cx, |store, cx| store.fail_text(e.to_string(), cx));
                return None;
            }
            _ => return None,
        };
        let dir = picked.first().and_then(|path| path.parent()).map(Path::to_path_buf);
        store.update(cx, |store, cx| {
            let media_dir = store.show.as_ref().map(|show| show.view.media_dir.clone()).unwrap_or_default();
            let dir = dir.filter(|dir| !is_inside_dir(&dir.to_string_lossy(), &media_dir));
            // Only a convenience: its answer does not matter.
            drop(store.request(|reply| Request::SetAudioDir(dir, reply), cx));
        });
        import_audio(&store, picked, cx).await
    })
}

/// Prepares adding the audio files `picked` (`importAudio`): files outside the media folder are offered to be
/// copied in, as [`pick_audio`] says. `None`: cancelled or every file skipped.
pub async fn import_audio(store: &Entity<Store>, picked: Vec<PathBuf>, cx: &mut AsyncApp) -> Option<Picked> {
    if picked.is_empty() {
        return None;
    }
    let media_dir =
        store.read_with(cx, |store, _| store.show.as_ref().map(|show| show.view.media_dir.clone()))?;
    let paths = picked.clone();
    // It reads whole files to compare them: off the UI thread and off the show thread.
    let check =
        cx.background_executor().spawn(async move { check_import(Path::new(&media_dir), &paths) }).await;
    let check = match check {
        Ok(check) => check,
        Err(e) => {
            store.update(cx, |store, cx| store.fail(&e, cx));
            return None;
        }
    };
    if check.outside.is_empty() {
        return Some(Picked { paths: picked, import: Import::default() });
    }
    let question = Ask {
        title: t!("media.copy_title"),
        text: format!("{} {}", outside_text(check.outside.len(), picked.len()), t!("media.copy_question")),
        answers: vec![
            Answer::new(t!("common.cancel")),
            Answer::new(t!("media.dont_copy")),
            Answer::focused(t!("media.copy")),
        ],
        escape: Some(0),
    };
    let answer = store.update(cx, |store, cx| store.ask(question, cx)).await;
    let answer = match answer {
        Some(1) => CopyAnswer::Link,
        Some(2) => CopyAnswer::Copy,
        _ => CopyAnswer::Cancel,
    };
    let chosen = if answer != CopyAnswer::Copy || check.clashes.is_empty() {
        Some(Choices::new())
    } else {
        let clashes = check
            .clashes
            .into_iter()
            .map(|clash| Clash { path: clash.path, existing: clash.existing, picked: clash.picked })
            .collect();
        store.update(cx, |store, cx| store.ask_clashes(clashes, cx)).await
    };
    decide(picked, check.identical, answer, chosen)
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
    fn inside_the_media_folder_or_not() {
        assert!(is_inside_dir("/show/media/", "/show/media"));
        assert!(is_inside_dir("/show/media/drums", "/show/media"));
        assert!(!is_inside_dir("/show/media2", "/show/media"));
        assert!(is_inside_dir("c:\\Show\\Media\\x", "C:\\show\\media"), "Windows paths ignore case");
    }

    #[test]
    fn picked_files_are_stored_as_answered() {
        let picked: Vec<PathBuf> = ["/a/x.wav", "/a/y.wav", "/a/z.wav"].map(PathBuf::from).to_vec();
        let identical = vec![PathBuf::from("/a/x.wav")];
        assert!(
            decide(picked.clone(), identical.clone(), CopyAnswer::Cancel, Some(Choices::new())).is_none()
        );
        let linked = decide(picked.clone(), identical.clone(), CopyAnswer::Link, None).unwrap();
        assert_eq!((linked.paths.len(), linked.import.copy_outside), (3, false));
        assert!(
            decide(picked.clone(), identical.clone(), CopyAnswer::Copy, None).is_none(),
            "clashes cancelled"
        );
        let chosen = Choices::from([(PathBuf::from("/a/y.wav"), OnClash::Skip)]);
        let copied = decide(picked.clone(), identical.clone(), CopyAnswer::Copy, Some(chosen)).unwrap();
        assert_eq!(copied.paths, [PathBuf::from("/a/x.wav"), PathBuf::from("/a/z.wav")]);
        assert!(copied.import.copy_outside);
        assert_eq!(copied.import.on_clash.get(&PathBuf::from("/a/x.wav")), Some(&OnClash::UseExisting));
        let all_skipped: Choices = picked.iter().map(|path| (path.clone(), OnClash::Skip)).collect();
        assert!(decide(picked, Vec::new(), CopyAnswer::Copy, Some(all_skipped)).is_none());
    }

    #[test]
    fn the_copy_question_counts_the_files_outside() {
        assert_eq!(outside_text(1, 1), t!("media.outside_one"));
        assert_eq!(outside_text(3, 3), t!("media.outside_all", count = 3));
        assert_eq!(outside_text(1, 3), t!("media.outside_some", count = 1, all = 3));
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
