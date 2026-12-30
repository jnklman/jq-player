//! The media folder: which files are missing, the footer's actions on the folder, and picking audio files: files from
//! outside the media folder are offered to be copied in, and for names taken there each file gets its own choice
//! ([`crate::dialogs::clash`]).

use std::path::{Path, PathBuf};

use gpui_kit::{App, AsyncApp, Entity, Task, Window};
use jq_backend::backend::Request;
use jq_backend::clean_media::{Cleaned, Unused, clean_media, unused_media};
use jq_backend::session::{Import, OnClash, check_import};
use jq_core::error::AppError;
use jq_core::{AUDIO_EXTENSIONS, CueName};
use jq_show::{Cue, CueId, CueKind};

use crate::cue::{cue_label, cue_name};
use crate::dialogs::clash::{Choices, Clash};
use crate::dialogs::question::{Answer, Ask};
use crate::errors::detail_text;
use crate::format;
use crate::i18n::t;
use crate::layout::Mode;
use crate::model::ShowModel;
use crate::pick::{self, Filter, Pick};
use crate::store::Store;

/// A missing file: its stored path and the cues using it, each named once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingFile {
    pub path: String,
    pub uses: Vec<(CueId, String)>,
}

/// The files that are missing, each once: a sound cue's file and the files of a playlist's items, in the order of the
/// cue list.
pub fn missing_files(show: &ShowModel) -> Vec<MissingFile> {
    let mut files: Vec<MissingFile> = Vec::new();
    let mut add = |path: &str, cue: &Cue| {
        let at = match files.iter().position(|file| file.path == path) {
            Some(at) => at,
            None => {
                files.push(MissingFile { path: path.to_owned(), uses: Vec::new() });
                files.len() - 1
            }
        };
        let uses = &mut files[at].uses;
        if !uses.iter().any(|(id, _)| *id == cue.id) {
            let name = CueName::of(&show.view.show, cue);
            uses.push((cue.id, if name.trigger_of.is_some() { cue_name(&name) } else { cue_label(cue) }));
        }
    };
    for cue in show.all_cues() {
        let Some(info) = show.info(cue.id) else {
            continue;
        };
        match &cue.kind {
            CueKind::Sound(sound) if info.missing => add(&sound.file, cue),
            CueKind::Playlist(playlist) => {
                for (item, _) in playlist
                    .items
                    .iter()
                    .zip(info.missing_items.iter().chain(std::iter::repeat(&false)))
                    .filter(|(_, missing)| **missing)
                {
                    add(&item.file, cue);
                }
            }
            _ => {}
        }
    }
    files
}

/// Whether the media folder can be changed now: not while cues run or wait, files are copied or searched for, or a
/// recovery is undecided; only in edit mode.
pub fn can_change_folder(store: &Store) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    let state = &store.state;
    show.mode() == Mode::Edit
        && show.view.recovery.is_none()
        && !state.searching
        && state.imports.is_empty()
        && state.is_idle()
}

/// The files being copied in, overall: how many and their mean progress in percent.
pub fn copying(store: &Store) -> Option<(usize, u32)> {
    let imports = &store.state.imports;
    if imports.is_empty() {
        return None;
    }
    let progress = imports.iter().map(|copy| f64::from(copy.progress)).sum::<f64>() / imports.len() as f64;
    Some((imports.len(), (progress * 100.0).round() as u32))
}

/// Asks for another media folder with the system's folder picker, starting in the current one, and stores it in the
/// show.
pub fn choose_folder(store: &Entity<Store>, window: &Window, cx: &mut App) {
    let start = store.read(cx).show.as_ref().map(|show| show.view.media_dir.clone());
    let chosen =
        pick::folder(store, Pick { title: Some(t!("media.choose_folder")), filter: None, start }, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        if let Some(dir) = chosen.await {
            store.update(cx, |store, cx| store.send(|reply| Request::SetMediaDir(dir, reply), cx));
        }
    })
    .detach();
}

/// Looks at the media files again.
pub fn rescan(store: &Entity<Store>, cx: &mut App) {
    store.read(cx).send(Request::RescanMedia, cx);
}

/// Opens the media folder in the system's file manager; a missing folder is an error notice.
pub fn open_media_folder(store: &Entity<Store>, cx: &mut App) {
    if let Some(dir) = store.read(cx).show.as_ref().map(|show| show.view.media_dir.clone()) {
        open_folder(store, &dir, cx);
    }
}

/// The same with any folder.
pub fn open_folder(store: &Entity<Store>, dir: &Path, cx: &mut App) {
    if dir.is_dir() {
        cx.open_with_system(dir);
    } else {
        let error = AppError::MediaDirNotFound { path: dir.display().to_string() };
        store.update(cx, |store, cx| store.fail(error, cx));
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

/// Whether `dir` is `root` or lies below it; separators (and on Windows paths the case) do not matter.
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

/// What the copy question says about the files outside the media folder.
pub fn outside_text(outside: usize, all: usize) -> String {
    if all == 1 {
        t!("media.outside_one")
    } else if outside == all {
        t!("media.outside_all", count = all)
    } else {
        t!("media.outside_some", count = outside, all = all)
    }
}

/// How picked files are stored once asked: `identical` paths use the file already there; `chosen` is the answer per
/// clashing file (`None`: cancelled; no clashes: empty). `None`: cancelled or every file skipped.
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

/// Whether `path` is an audio file by its extension, in any case.
pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.iter().any(|audio| audio.eq_ignore_ascii_case(ext)))
}

/// Lets the operator pick audio files (with `multiple` false at most one), starting in the folder last picked from
/// (else the media folder), and prepares adding them ([`import_audio`]). The folder picked from is stored (none for the
/// media folder, so it follows another show). `None`: cancelled or every file skipped.
pub fn pick_audio(
    store: &Entity<Store>,
    multiple: bool,
    window: &Window,
    cx: &mut App,
) -> Task<Option<Picked>> {
    let start = store
        .read(cx)
        .show
        .as_ref()
        .map(|show| show.view.settings.audio_dir.clone().unwrap_or_else(|| show.view.media_dir.clone()));
    let filter = Filter { name: t!("add.audio"), extensions: AUDIO_EXTENSIONS };
    let chosen = pick::files(store, Pick { title: None, filter: Some(filter), start }, multiple, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let picked = chosen.await;
        if picked.is_empty() {
            return None;
        }
        let dir = picked.first().and_then(|path| path.parent()).map(Path::to_path_buf);
        store.update(cx, |store, cx| {
            let media_dir = store.show.as_ref().map(|show| show.view.media_dir.clone()).unwrap_or_default();
            let dir = dir.filter(|dir| !is_inside_dir(&dir.to_string_lossy(), &media_dir.to_string_lossy()));
            // Only a convenience: its answer does not matter.
            drop(store.request(|reply| Request::SetAudioDir(dir, reply), cx));
        });
        import_audio(&store, picked, cx).await
    })
}

/// Prepares adding the audio files `picked`: files outside the media folder are offered to be copied in, as
/// [`pick_audio`] says. `None`: cancelled or every file skipped.
pub async fn import_audio(store: &Entity<Store>, picked: Vec<PathBuf>, cx: &mut AsyncApp) -> Option<Picked> {
    if picked.is_empty() {
        return None;
    }
    let media_dir =
        store.read_with(cx, |store, _| store.show.as_ref().map(|show| show.view.media_dir.clone()))?;
    let paths = picked.clone();
    // It reads whole files to compare them: off the UI thread and off the show thread.
    let check = cx.background_executor().spawn(async move { check_import(&media_dir, &paths) }).await;
    let check = match check {
        Ok(check) => check,
        Err(e) => {
            store.update(cx, |store, cx| store.fail(e, cx));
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

/// Lists the files no cue uses and deletes them once confirmed; each step asks or tells in a question, a refusal is an
/// error notice. The folder is read and the files deleted off the UI thread.
pub async fn clean_media_folder(store: &Entity<Store>, cx: &mut AsyncApp) {
    let backend = store.read_with(cx, |store, _| store.backend().clone());
    let listed = backend.clone();
    let unused = cx.background_executor().spawn(async move { unused_media(&listed) }).await;
    let unused = match unused {
        Ok(unused) => unused,
        Err(e) => return store.update(cx, |store, cx| store.fail(e, cx)),
    };
    if unused.files.is_empty() {
        let _ = store
            .update(cx, |store, cx| store.ask(told(t!("media.clean_title"), t!("media.clean_all_used")), cx))
            .await;
        return;
    }
    let answer = store.update(cx, |store, cx| store.ask(clean_question(&unused), cx)).await;
    if answer != Some(1) {
        return;
    }
    let files = unused.files.into_iter().map(|file| file.file).collect();
    let cleaned = cx.background_executor().spawn(async move { clean_media(&backend, files) }).await;
    match cleaned {
        Ok(cleaned) => {
            let _ = store
                .update(cx, |store, cx| store.ask(told(t!("media.clean_done"), cleaned_text(&cleaned)), cx))
                .await;
        }
        Err(e) => store.update(cx, |store, cx| store.fail(e, cx)),
    }
}

/// A question with only "OK" (Esc answers it too).
fn told(title: String, text: String) -> Ask {
    Ask { title, text, answers: vec![Answer::focused(t!("common.ok"))], escape: Some(0) }
}

/// Whether to delete the `unused` files for good: their count and size, the first eight by name, and a warning if other
/// shows may use them. Answer 1 deletes.
pub fn clean_question(unused: &Unused) -> Ask {
    let files = &unused.files;
    let bytes = files.iter().map(|file| file.bytes).sum();
    let mut shown: Vec<String> = files.iter().take(8).map(|file| format!("• {}", file.file)).collect();
    if files.len() > shown.len() {
        shown.push(t!("media.clean_more", count = files.len() - shown.len()));
    }
    let size = format::megabytes(bytes);
    let mut text =
        format!("{}\n\n{}", t!("media.clean_text", count = files.len(), size = size), shown.join("\n"));
    for note in [unused.shared.then(|| t!("media.clean_shared")), Some(t!("media.clean_irreversible"))] {
        text.extend(note.map(|note| format!("\n\n{note}")));
    }
    Ask {
        title: t!("media.clean_question"),
        text,
        answers: vec![Answer::focused(t!("common.cancel")), Answer::danger(t!("common.delete"))],
        escape: Some(0),
    }
}

/// What cleaning up did: the count deleted, then each file that was not, with its reason.
pub fn cleaned_text(cleaned: &Cleaned) -> String {
    let deleted = t!("media.clean_deleted", count = cleaned.deleted);
    if cleaned.failed.is_empty() {
        return deleted;
    }
    let failed: Vec<String> = cleaned.failed.iter().map(detail_text).collect();
    format!("{deleted}\n\n{}\n{}", t!("media.clean_failed"), failed.join("\n"))
}

#[cfg(test)]
mod tests {
    use jq_backend::clean_media::UnusedFile;
    use jq_show::{PlaylistCue, Show, SoundCue};

    use super::*;
    use crate::model::{CueInfo, Import, View};

    fn sound(file: &str) -> Cue {
        Cue::new(CueKind::Sound(SoundCue::new(file)))
    }

    fn missing() -> CueInfo {
        CueInfo { missing: true, ..CueInfo::default() }
    }

    #[test]
    fn audio_files_are_told_by_their_extension() {
        assert!(is_audio_file(Path::new("/show/Thunder.WAV")));
        assert!(is_audio_file(Path::new("music.flac")));
        assert!(!is_audio_file(Path::new("notes.txt")));
        assert!(!is_audio_file(Path::new("wav")));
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
        let files = missing_files(&show);
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["a.wav", "y.wav"]);
        let users = |file: &MissingFile| file.uses.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        assert_eq!(users(&files[0]), [one.id, two.id, list.id], "each cue once");
        assert_eq!(users(&files[1]), [list.id]);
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

    /// The question lists eight files and the rest as a count; Delete is the destructive answer, Cancel the default.
    #[test]
    fn the_clean_up_question_lists_the_files() {
        let files = (1..=10).map(|n| UnusedFile { file: format!("f{n}.wav"), bytes: 1 << 20 }).collect();
        let mut unused = Unused { files, shared: false };
        let question = clean_question(&unused);
        assert!(question.text.starts_with(&t!(
            "media.clean_text",
            count = 10,
            size = format::megabytes(10 << 20)
        )));
        assert!(question.text.contains(
            "• f8.wav
"
        ));
        assert!(!question.text.contains("f9.wav"));
        assert!(question.text.contains(&t!("media.clean_more", count = 2)));
        assert!(question.answers[0].focus && question.answers[1].danger);

        assert!(!question.text.contains(&t!("media.clean_shared")));
        unused.shared = true;
        assert!(clean_question(&unused).text.contains(&t!("media.clean_shared")));
    }

    #[test]
    fn what_was_not_deleted_is_worded() {
        let reason = jq_i18n::Detail::text("busy");
        let cleaned = Cleaned { deleted: 2, failed: vec![jq_show::paths::file_detail("a.wav", reason)] };
        let text = cleaned_text(&cleaned);
        assert!(text.starts_with(&t!("media.clean_deleted", count = 2)));
        assert!(text.contains("a.wav") && text.contains("busy") && !text.contains('{'), "{text}");
        assert_eq!(
            cleaned_text(&Cleaned { deleted: 1, failed: vec![] }),
            t!("media.clean_deleted", count = 1)
        );
    }
}
