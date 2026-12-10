//! What a start says when another jQ Player runs but could not be reached (`single_instance.rs`): it ends without a
//! window of its own, so the system's message box says why (GPUI has not started). A start from the file manager has
//! no console, so without it nothing would seem to happen.

use std::path::Path;

use jq_core::LocalSettings;

/// Says it in the system's message box and waits until that is closed.
pub fn tell(settings_file: &Path) {
    platform::show(&text(settings_file));
}

/// The text, in the language of the settings (they are not applied yet in this start).
fn text(settings_file: &Path) -> String {
    let settings = LocalSettings::load_general(settings_file).unwrap_or_default();
    crate::i18n::translate_in(jq_i18n::resolve(&settings.language), "start.not_answering", &[])
}

#[cfg(not(target_os = "linux"))]
mod platform {
    pub fn show(text: &str) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("jQ Player")
            .set_description(text)
            .show();
    }
}

/// Linux has no message box of its own: the desktop's command for one, GNOME's or KDE's. Without either the text on
/// stderr has to do.
#[cfg(target_os = "linux")]
mod platform {
    use std::process::Command;

    pub fn show(text: &str) {
        let mut zenity = Command::new("zenity");
        zenity.args(["--error", "--no-markup", "--title=jQ Player"]).arg(format!("--text={text}"));
        let mut kdialog = Command::new("kdialog");
        kdialog.args(["--title", "jQ Player", "--error", text]);
        for mut command in [zenity, kdialog] {
            // Started is enough: how it was closed says nothing.
            if command.status().is_ok() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_the_language_of_the_settings() {
        let file = std::env::temp_dir().join(format!("jq-app-not-answering-{}.json", std::process::id()));
        for (code, part) in [("de", "läuft bereits"), ("en", "already running")] {
            std::fs::write(&file, format!(r#"{{"language": "{code}"}}"#)).unwrap();
            let text = text(&file);
            assert!(text.contains(part), "{code}: {text}");
        }
        // Without readable settings in the system's language.
        std::fs::write(&file, "{").unwrap();
        assert!(text(&file).contains("jQ Player"));
        let _ = std::fs::remove_file(&file);
    }
}
