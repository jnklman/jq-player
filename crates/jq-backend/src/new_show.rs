//! Creating a show as the operator set it up ([`NewShowOptions`]).

use jq_core::NewShowOptions;
use jq_show::{Show, ShowFile};

use jq_core::error::{AppError, Error};
use jq_show::paths::real_path;

use crate::session::{check_preset, stored_media_root};

/// Creates the show `name`. On failure nothing is left behind.
pub fn create(name: &str, options: &NewShowOptions) -> Result<ShowFile, Error> {
    let Some(dir) = &options.dir else {
        return Err(AppError::NotAFolder { path: String::new() }.into());
    };
    check_preset(&options.show)?;
    let name = name.trim();
    let mut show = Show { name: name.to_owned(), ..Show::default() };
    options.show.clone().apply(&mut show);
    if !options.create_media {
        let media = options.media_dir.clone().unwrap_or_default();
        let dir =
            real_path(dir).map_err(|e| Error::from(AppError::ShowDirUnreachable { error: e.to_string() }))?;
        // The show's own folder does not exist yet, so the media folder cannot be in it.
        let show_dir = if options.create_folder { dir.join(name) } else { dir };
        show.media_root = stored_media_root(&show_dir, &media)?;
    }
    ShowFile::create(dir, show, options.create_folder, options.create_media).map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use jq_show::{LevelLimits, Numbering, ShowPreset};

    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-new-show-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn options(dir: &Path) -> NewShowOptions {
        NewShowOptions { dir: Some(dir.to_owned()), ..NewShowOptions::default() }
    }

    #[test]
    fn a_new_show_has_the_chosen_settings() {
        let dir = tempdir("settings");
        let preset =
            ShowPreset { numbering: Numbering::Parts, loudness_target: -16.0, ..ShowPreset::default() };
        let file = create(" Hamlet ", &NewShowOptions { show: preset.clone(), ..options(&dir) }).unwrap();
        assert_eq!(file.path, dir.join("Hamlet/Hamlet.jqshow"));
        assert!(dir.join("Hamlet/media").is_dir());
        let saved = ShowFile::load(&file.path).unwrap().show;
        assert_eq!((saved.name.as_str(), ShowPreset::of(&saved)), ("Hamlet", preset.clone()));

        let limits = LevelLimits { max_db: -60.0, min_db: 0.0 };
        let bad = ShowPreset { level_limits: limits, ..preset };
        assert!(create("Macbeth", &NewShowOptions { show: bad, ..options(&dir) }).is_err());
        assert!(!dir.join("Macbeth").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_existing_media_folder_is_linked() {
        let dir = tempdir("media");
        let sounds = dir.join("sounds");
        std::fs::create_dir(&sounds).unwrap();
        let existing =
            NewShowOptions { create_media: false, media_dir: Some(sounds.clone()), ..options(&dir) };
        let own = create("A", &existing).unwrap();
        assert_eq!(real_path(&own.media_dir()).unwrap(), real_path(&sounds).unwrap());
        assert!(Path::new(&own.show.media_root).is_absolute());
        // Inside the show file's folder it is stored relative, so the folder can be moved.
        let direct = create("B", &NewShowOptions { create_folder: false, ..existing.clone() }).unwrap();
        assert_eq!((direct.path, direct.show.media_root.as_str()), (dir.join("B.jqshow"), "sounds"));

        let gone = NewShowOptions { media_dir: Some(dir.join("gone")), ..existing };
        assert!(matches!(create("C", &gone), Err(Error::App(AppError::MediaDirUnreachable { .. }))));
        assert!(!dir.join("C").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
