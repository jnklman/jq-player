//! What the backup keeps on its disk for the case that the primary is not there.

use super::*;

/// The files of shows in the only folder among the copies.
fn copies(backup: &Path) -> Vec<PathBuf> {
    let folder = std::fs::read_dir(backup.join("copies")).unwrap().next().unwrap().unwrap().path();
    let files = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    let mut files: Vec<PathBuf> =
        files.filter(|path| path.extension().is_some_and(|ext| ext == "jqshow")).collect();
    files.sort();
    files
}

#[test]
fn the_backup_finds_the_show_whatever_its_file_is_called() {
    let (pair, mut cues) = pair("renamed");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    // The same show in a file with another name, while the backup has its copy open.
    let file = folder.join("Hamlet/Macbeth.jqshow");
    std::fs::rename(folder.join("Hamlet/Hamlet.jqshow"), &file).unwrap();
    let primary = start(&lan, "primary", &folder);
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    backup.until_phase(Phase::Following);
    primary.edits();
    cues.push(primary.add_wait());
    backup.until_cues(&cues);
    primary.crash();
    let folder = backup.crash();
    let known = std::fs::read_to_string(folder.join("redundancy.json")).unwrap();
    let known: serde_json::Value = serde_json::from_str(&known).unwrap();
    let noted = known["shows"].as_object().unwrap().values().next().unwrap()["copy"].as_str();
    assert_eq!(noted, copies(&folder)[0].file_name().unwrap().to_str());
    let backup = start(&lan, "backup", &folder);
    backup.until_cues(&cues);

    // It is not called what this computer has noted.
    let folder = backup.crash();
    let [copy] = &copies(&folder)[..] else { panic!("{:?}", copies(&folder)) };
    std::fs::rename(copy, copy.with_file_name("Else.jqshow")).unwrap();
    std::fs::copy(copy.with_file_name("Else.jqshow"), copy.with_file_name("Else.version-3.jqshow")).unwrap();
    let backup = start(&lan, "backup", &folder);
    backup.until_cues(&cues);
    let path = backup.told.lock().unwrap().view.as_ref().unwrap().path.clone();
    assert_eq!(path.file_name().unwrap(), "Else.jqshow");

    // There is none at all: that is said.
    let folder = backup.crash();
    copies(&folder).iter().for_each(|copy| std::fs::remove_file(copy).unwrap());
    let backup = start(&lan, "backup", &folder);
    backup
        .until("says so", |told| told.notices.iter().any(|notice| matches!(notice, Notice::CopyGone { .. })));
    backup.machine.crash();
    backup.writer.flush_all();
    drop(lan);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_version_that_gives_way_is_not_lost_where_it_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let writable = |folder: &Path, writable: bool| {
        let mode = if writable { 0o700 } else { 0o500 };
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // Beside its show the primary may not write: among the copies then.
    let (pair, saved, _) = older("kept-elsewhere");
    let folder = pair.primary.dir.join("Hamlet");
    writable(&folder, false);
    pair.primary.call(Call::Answer(Answer::Theirs)).unwrap();
    let path = pair.primary.until_kept();
    writable(&folder, true);
    assert!(path.starts_with(pair.primary.dir.join("copies")));
    assert_eq!(ids(&ShowFile::load(&path).unwrap().show), saved);
    pair.end();

    // The backup may write nowhere for a while.
    let (pair, _, cues) = older("kept-later");
    let folder = copies(&pair.backup.dir)[0].parent().unwrap().to_owned();
    writable(&folder, false);
    pair.primary.call(Call::Answer(Answer::Mine)).unwrap();
    let not_kept = |told: &Told| {
        told.notices.iter().filter(|notice| matches!(notice, Notice::VersionNotKept { .. })).count()
    };
    pair.backup.until("told", |told| not_kept(told) == 1);
    std::thread::sleep(Duration::from_millis(5500));
    writable(&folder, true);
    let path = pair.backup.until_kept();
    assert_eq!(not_kept(&pair.backup.told.lock().unwrap()), 1, "once");
    assert_eq!(ids(&ShowFile::load(&path).unwrap().show), cues);
    pair.end();
}
