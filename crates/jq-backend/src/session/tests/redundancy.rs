//! The show as one of two computers has it.

use std::sync::Arc;

use jq_show::{Apart, MediaPlace, Outside};

use super::*;

fn sound(file: &str) -> Cue {
    Cue::new(CueKind::Sound(SoundCue::new(file)))
}

fn files(session: &Session) -> Vec<String> {
    session.used_files().cloned().collect()
}

/// A folder with the show "Show", whose one file is outside its media folder, and that file.
fn with_file_outside(name: &str) -> (PathBuf, String) {
    let dir = tempdir(name);
    let own = dir.join("sounds/rain.wav");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::create_dir(dir.join("media")).unwrap();
    std::fs::write(&own, b"mine").unwrap();
    let own = own.to_string_lossy().into_owned();
    let show = Show { cues: vec![sound(&own)], media_root: "media".into(), ..Show::default() };
    ShowFile::new(dir.join("Show.jqshow"), show).save().unwrap();
    (dir, own)
}

/// The other computer had another file at the same path: that is heard, also after the show is saved and opened again, and
/// this computer's stays as it is.
#[test]
fn a_file_of_the_other_computer_is_found_once_the_show_is_this_ones_own_again() {
    let (dir, own) = with_file_outside("redundancy-own");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = dir.join("media");
    let outside = Outside { folder: media.join("jq-player-outside"), which: Apart::default() };
    let place = MediaPlace { dir: media.clone(), outside: Some(Arc::new(outside)) };
    let theirs = place.resolve(&own);
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    std::fs::write(&theirs, b"theirs").unwrap();
    session.go_on_as_copy(dir.join("copies/Show.jqshow"), place);
    let plays = |session: &Session| session.media_place().resolve(&files(session)[0]);
    assert_eq!((plays(&session), files(&session)), (theirs.clone(), vec![own.clone()]));
    let revision = session.revision();

    session.edit_media_here();
    session.go_on_as_own(dir.join("Show.jqshow"), 1);
    assert_eq!(plays(&session), theirs);
    assert_ne!(session.revision(), revision, "the other computer is told");
    assert!(session.is_unsaved());
    save(&mut session, &writer).unwrap();
    drop(session);
    let session = open_session(&dir, &writer);
    assert_eq!(plays(&session), theirs);
    assert_eq!(std::fs::read(&own).unwrap(), b"mine");
    // The show as it was is kept, and has this computer's own.
    let kept = ShowFile::load(&dir.join("Show.version-1.jqshow")).unwrap();
    assert_eq!(kept.show.cues[0].media_files(), [&own]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A path that came with the other computer's version does not name a file of this one.
#[test]
fn files_of_a_version_taken_from_the_other_computer_are_not_looked_up_outside() {
    let (dir, own) = with_file_outside("redundancy-theirs");
    let secret = dir.join("sounds/secret.wav");
    std::fs::write(&secret, b"mine too").unwrap();
    let stored = secret.to_string_lossy().into_owned();
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let mut show = session.show().clone();
    show.cues.extend([sound(&stored), sound("../sounds/secret.wav"), sound("new.wav")]);
    session.take_version(show, &mut Vec::new());
    let place = session.media_place();
    assert_eq!(place.resolve(&own), Path::new(&own), "this one's own version has it");
    for stored in [&stored, "../sounds/secret.wav"] {
        assert_eq!(place.resolve(stored).parent(), Some(&*dir.join("media/jq-player-outside")), "{stored}");
    }
    assert_eq!(place.resolve("new.wav"), dir.join("media/new.wav"));
    // Picked by the user it is this computer's.
    let import = Import::default();
    assert_eq!(session.store_media(&secret, &import, &mut Vec::new()).unwrap().as_ref(), Some(&stored));
    assert_eq!(session.media_place().resolve(&stored), secret);
    assert_eq!(session.files_apart().into_iter().collect::<Vec<_>>(), ["../sounds/secret.wav"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Once the other computer goes on in its own file of the show, it names a file that came to it by where it is there: here
/// that is the same file under another name.
#[test]
fn a_file_with_another_name_at_the_same_place_is_looked_at() {
    let (dir, own) = with_file_outside("redundancy-renamed");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = dir.join("media");
    let outside = Outside { folder: media.join("jq-player-outside"), which: Apart::default() };
    let place = MediaPlace { dir: media, outside: Some(Arc::new(outside)) };
    let here = place.resolve(&own);
    std::fs::create_dir_all(here.parent().unwrap()).unwrap();
    std::fs::write(&here, b"theirs").unwrap();
    session.go_on_as_copy(dir.join("copies/Show.jqshow"), place.clone());
    tick_until(&mut session, &mut Vec::new(), |session| !session.is_reading_media());

    let renamed = place.inside(&own).unwrap();
    assert_eq!(place.resolve(&renamed), here);
    let show = Show { cues: vec![sound(&renamed)], ..session.show().clone() };
    session.receive(show, String::new());
    assert!(session.is_reading_media());
    tick_until(&mut session, &mut Vec::new(), |session| !session.is_reading_media());
    assert!(session.missing_files().is_empty());
    drop(session);
    std::fs::remove_dir_all(dir).unwrap();
}
