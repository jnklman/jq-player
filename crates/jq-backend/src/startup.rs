//! What the program opens when it starts: a show given on the command line, or the last show (opened at once or only
//! offered on the start screen, as the settings say). A show opened at start that does not run for [`GRACE`] counts as
//! having crashed the program: on the next start it is only offered.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use jq_core::{LocalSettings, Notice, RedundancyRole, Startup};

use crate::backend::Request;
use crate::writer::{Key, Writer};

/// A show opened at startup that runs this long did not crash the program.
pub const GRACE: Duration = Duration::from_secs(5);

/// What the program does with shows as it starts.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Opened right away.
    pub open: Option<PathBuf>,
    /// Offered on the start screen.
    pub offer: Option<PathBuf>,
}

/// Decides from the settings file `settings` what to open (`cli`: a show given on the command line, which wins), marks
/// in it whether a show is being opened at start, and tells the show thread once that show has run for [`GRACE`]. Before
/// anything else is written to the settings file: the marks go through `writer`, like every other write of it.
pub fn plan(
    settings: &Path,
    writer: &Writer,
    tx: &Sender<Request>,
    cli: Option<PathBuf>,
) -> std::io::Result<Plan> {
    let set_pending = |pending: bool| {
        let path = settings.to_path_buf();
        writer.submit(Some(Key::new(path.clone(), "startup")), move || {
            // A failure here is not worth a notice.
            let _ = Startup::set_pending(&path, pending);
            Ok(())
        });
    };
    // A backup has the primary's shows, or the one it had last (`crate::redundancy`).
    let is_backup = LocalSettings::load_general(settings)
        .is_ok_and(|settings| settings.redundancy.role == RedundancyRole::Backup);
    let last = if is_backup { Startup::Nothing } else { Startup::read(settings, cli.is_some()) };
    Ok(match last {
        Startup::Open(path) => {
            // Cleared once the show has run for a while; still set on the next start, it is only offered then.
            set_pending(true);
            let survived = tx.clone();
            std::thread::Builder::new().name("jq-startup".into()).spawn(move || {
                std::thread::sleep(GRACE);
                let _ = survived.send(Request::StartupSurvived);
            })?;
            Plan { open: Some(path), offer: None }
        }
        Startup::Ask(path) => {
            set_pending(false);
            Plan { open: None, offer: Some(path) }
        }
        Startup::Nothing => {
            set_pending(false);
            Plan { open: cli, offer: None }
        }
    })
}

/// Opens `path` as the program starts. A failure is said with `failed` (the notice and the path, which the start screen
/// should offer then, where opening it again shows why), from a thread of its own; without it the operator would only
/// see the start screen. Requests sent after this one are answered after the show is open.
pub fn open(
    tx: &Sender<Request>,
    path: PathBuf,
    failed: impl FnOnce(Notice, PathBuf) + Send + 'static,
) -> std::io::Result<()> {
    let (reply, opened) = mpsc::channel();
    let _ = tx.send(Request::Open(path.clone(), reply));
    std::thread::Builder::new().name("jq-startup-open".into()).spawn(move || {
        let Ok(Err(e)) = opened.recv() else { return };
        let notice = Notice::StartupOpenFailed { path: path.display().to_string(), error: e };
        failed(notice, path);
    })?;
    Ok(())
}

/// The show file among the command-line arguments (opened from the file manager), relative to `cwd`.
pub fn show_arg(args: impl IntoIterator<Item = impl Into<PathBuf>>, cwd: &Path) -> Option<PathBuf> {
    arg_with(args, cwd, jq_show::SHOW_FILE_EXTENSION)
}

/// The same for a cue library file.
pub fn library_arg(args: impl IntoIterator<Item = impl Into<PathBuf>>, cwd: &Path) -> Option<PathBuf> {
    arg_with(args, cwd, jq_library::EXTENSION)
}

fn arg_with(
    args: impl IntoIterator<Item = impl Into<PathBuf>>,
    cwd: &Path,
    extension: &str,
) -> Option<PathBuf> {
    args.into_iter()
        .map(Into::into)
        .find(|path| jq_show::paths::has_extension(path, extension))
        .map(|path| cwd.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn show_arg_finds_the_show_file() {
        let cwd = Path::new("/home/op");
        assert_eq!(show_arg(args(&["--flag", "Show/Show.jqshow"]), cwd), Some(cwd.join("Show/Show.jqshow")));
        assert_eq!(show_arg(args(&["/shows/a.jqshow"]), cwd), Some(PathBuf::from("/shows/a.jqshow")));
        assert_eq!(show_arg(args(&["/shows/A.JQSHOW"]), cwd), Some(PathBuf::from("/shows/A.JQSHOW")));
        assert_eq!(show_arg(args(&["notes.txt", "show.jq", "fakejqshow"]), cwd), None);
        assert_eq!(show_arg(args(&[]), cwd), None);
    }

    #[test]
    fn library_arg_finds_the_library_file() {
        let cwd = Path::new("/home/op");
        assert_eq!(
            library_arg(args(&["Downloads/x32.jqlibrary"]), cwd),
            Some(cwd.join("Downloads/x32.jqlibrary"))
        );
        assert_eq!(library_arg(args(&["/shows/a.jqshow"]), cwd), None);
        assert_eq!(show_arg(args(&["/l/x32.jqlibrary"]), cwd), None);
    }

    #[test]
    fn without_settings_the_command_line_show_is_opened() {
        let dir = tempdir("startup");
        let (writer, _writes) = Writer::spawn();
        let (tx, _rx) = mpsc::channel();
        let cli = PathBuf::from("/shows/a.jqshow");
        let plan = plan(&dir.join("settings.json"), &writer, &tx, Some(cli.clone())).unwrap();
        assert_eq!(plan, Plan { open: Some(cli), offer: None });
        assert_eq!(plan_none(&dir, &writer, &tx), Plan::default());
        writer.flush(Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn plan_none(dir: &Path, writer: &Writer, tx: &Sender<Request>) -> Plan {
        plan(&dir.join("settings.json"), writer, tx, None).unwrap()
    }
}
