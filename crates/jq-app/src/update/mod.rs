//! Self-update from the latest GitHub release (`latest.json`, `scripts/updater-manifest.mjs`), as the Tauri builds'
//! updater did it, so copies installed by either update from the same releases. Only ever on the operator's request:
//! the check is a button in the About dialog (or, with the setting `check_updates`, a look a while after the start,
//! which shows an info notice leading there), and installing is refused while a show could be disturbed, because the
//! program ends for it. Idle show mode allows it; a locked one does not. Where the program does not have to end for
//! the installer (Linux), it looks again once the new version is in place: a cue may have started while the system
//! asked for the password. Then it goes on, and the new version starts with the next start.
//!
//! The state is the [`Updater`] entity, a global the About dialog observes; the network runs on threads of its own.

mod bundle;
mod install;
mod net;
mod release;

use std::time::Duration;

use gpui_kit::{App, AppContext, AsyncApp, Entity, Global};
use jq_backend::backend::CloseCheck;
use jq_backend::error::{AppError, Error};
use jq_i18n::Detail;

use crate::notices::Link;
use crate::store::Store;

pub use install::wait_for_previous;
use release::Release;

/// Lets the program settle (audio, show) before it touches the network.
const STARTUP_DELAY: Duration = Duration::from_secs(10);
/// How long queued settings and autosave writes may take before installing.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// What the About dialog shows.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    Current,
    /// A newer version, by its number.
    Available(String),
    /// Downloading (percent, if the server tells the size) and installing.
    Installing(Option<u8>),
    /// Installed, by its number, but not started: it runs from the next start on.
    Installed(String),
    /// Worded by `errors.rs`.
    Failed(Error),
}

/// The update state and the release the last check found, which installing takes (a failed install keeps it, so a
/// retry needs no new check).
pub struct Updater {
    pub state: UpdateState,
    pending: Option<Release>,
    /// The version already in place for the next start: only a newer one is offered from then on.
    installed: Option<String>,
}

struct Global_(Entity<Updater>);

impl Global for Global_ {}

impl Updater {
    /// The program's updater, made the first time it is asked for.
    pub fn global(cx: &mut App) -> Entity<Updater> {
        if let Some(global) = cx.try_global::<Global_>() {
            return global.0.clone();
        }
        let updater = cx.new(|_| Updater { state: UpdateState::Idle, pending: None, installed: None });
        cx.set_global(Global_(updater.clone()));
        updater
    }

    fn busy(&self) -> bool {
        matches!(self.state, UpdateState::Checking | UpdateState::Installing(_))
    }

    fn set(this: &Entity<Self>, state: UpdateState, cx: &mut AsyncApp) {
        this.update(cx, |this, cx| {
            this.state = state;
            cx.notify();
        });
    }

    /// What a check that found `release` comes to; the version to offer.
    fn found(&mut self, release: Option<Release>) -> Option<String> {
        let version = release.as_ref().map(|release| release.version.clone());
        self.state = match (&version, &self.installed) {
            (Some(version), _) => UpdateState::Available(version.clone()),
            (None, Some(installed)) => UpdateState::Installed(installed.clone()),
            (None, None) => UpdateState::Current,
        };
        self.pending = release;
        version
    }

    fn fail(this: &Entity<Self>, error: Error, cx: &mut AsyncApp) {
        Self::set(this, UpdateState::Failed(error), cx);
    }
}

/// The targets of `latest.json` this copy takes its file from; a copy not packaged looks for the system's, and only
/// installing refuses it.
fn targets() -> Vec<String> {
    match bundle::current() {
        Some(bundle) => bundle.targets().to_vec(),
        None => {
            let os = if cfg!(windows) { "windows" } else { std::env::consts::OS };
            vec![format!("{os}-{}", std::env::consts::ARCH)]
        }
    }
}

/// Runs `work` on a thread of its own and waits for it without blocking the UI.
async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("jq-update".into())
        .spawn(move || {
            let _ = tx.send_blocking(work());
        })
        .ok()?;
    rx.recv().await.ok()
}

/// Looks for a newer release; the About dialog shows the outcome. The release found, if any.
pub fn check(cx: &mut App) -> gpui_kit::Task<Option<String>> {
    let updater = Updater::global(cx);
    if updater.read(cx).busy() {
        return gpui_kit::Task::ready(None);
    }
    updater.update(cx, |this, cx| {
        this.state = UpdateState::Checking;
        cx.notify();
    });
    let current = updater.read(cx).installed.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    cx.spawn(async move |cx| {
        let found = off_thread(move || {
            let json = net::manifest()?;
            release::newer(&json, &current, &targets())
        })
        .await
        .unwrap_or_else(|| Err(Detail::text("")));
        match found {
            Ok(release) => updater.update(cx, |this, cx| {
                cx.notify();
                this.found(release)
            }),
            Err(error) => {
                Updater::fail(&updater, AppError::UpdateCheckFailed { error }.into(), cx);
                None
            }
        }
    })
}

/// With the setting `check_updates`, looks for a newer release a while after the start and tells the operator with an
/// info notice that leads to the About dialog. Failures (offline, no release yet) say nothing: nobody asked. Not in a
/// development build.
pub fn check_at_startup(enabled: bool, store: Entity<Store>, cx: &mut App) {
    if !enabled || cfg!(debug_assertions) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_DELAY).await;
        let Some(version) = cx.update(check).await else {
            // The About dialog was not asked: a failure stays out of its way.
            let updater = cx.update(Updater::global);
            updater.update(cx, |this, cx| {
                if matches!(this.state, UpdateState::Failed(_)) {
                    this.state = UpdateState::Idle;
                    cx.notify();
                }
            });
            return;
        };
        store.update(cx, |store, cx| {
            store.inform(
                "update.notice",
                vec![("version", version)],
                Some(("update.notice_action", Link::About)),
                cx,
            )
        });
    })
    .detach();
}

/// Refuses an update while the show could be disturbed: locked show mode, cues running, files being copied in,
/// unsaved changes. Show mode alone does not count: between performances the operator may update.
fn allows(check: Option<CloseCheck>) -> Result<(), Error> {
    match check {
        Some(check) if check.show_mode_locked => Err(AppError::UpdateLocked.into()),
        Some(check) if check.running > 0 || check.imports > 0 => Err(AppError::UpdateBusy.into()),
        Some(check) if check.dirty => Err(AppError::UpdateUnsaved.into()),
        _ => Ok(()),
    }
}

/// Refuses an update this copy cannot install.
fn installable() -> Result<bundle::Bundle, Error> {
    if crate::paths::portable() {
        return Err(AppError::UpdatePortable.into());
    }
    bundle::current().ok_or_else(|| AppError::UpdateNotBundled.into())
}

/// Puts what is still queued on disk, for the program to end.
async fn flush(store: &Entity<Store>, cx: &mut AsyncApp) -> Result<(), Error> {
    crate::shows::queue_pending(store, cx).await;
    if let Some(writer) = store.read_with(cx, |store, _| store.writer()) {
        let flushed = cx.background_executor().spawn(async move { writer.flush(FLUSH_TIMEOUT) }).await;
        if !flushed {
            return Err(AppError::UpdateWritesPending.into());
        }
    }
    Ok(())
}

/// The version `version` is in place but this program goes on: told to the operator, and not offered again.
fn leave_for_next_start(store: &Entity<Store>, updater: &Entity<Updater>, version: String, cx: &mut App) {
    updater.update(cx, |this, cx| {
        this.state = UpdateState::Installed(version.clone());
        this.installed = Some(version.clone());
        this.pending = None;
        cx.notify();
    });
    store.update(cx, |store, cx| store.inform("update.installed", vec![("version", version)], None, cx));
}

/// Downloads and installs the release the last check found, then the program ends and the new version starts.
/// Checked before the download and again right before installing, since the download takes a while: the
/// show, and that what is still queued is on disk. Where the new version is started from here, both once more before
/// that; if the show would be disturbed by then, this program goes on.
pub fn install(store: &Entity<Store>, cx: &mut App) {
    let updater = Updater::global(cx);
    // A second click before the button went: the first one's run goes on.
    if updater.read(cx).busy() {
        return;
    }
    let refused = match installable() {
        Err(error) => Some(error),
        Ok(_) if updater.read(cx).pending.is_none() => Some(AppError::UpdateNonePending.into()),
        Ok(_) => None,
    };
    if let Some(error) = refused {
        updater.update(cx, |this, cx| {
            this.state = UpdateState::Failed(error);
            cx.notify();
        });
        return;
    }
    let Some(release) = updater.read(cx).pending.clone() else { return };
    updater.update(cx, |this, cx| {
        this.state = UpdateState::Installing(None);
        cx.notify();
    });
    let store = store.clone();
    cx.spawn(async move |cx| {
        if let Err(error) = install_steps(&store, &updater, release, cx).await {
            Updater::fail(&updater, error, cx);
        }
    })
    .detach();
}

async fn install_steps(
    store: &Entity<Store>,
    updater: &Entity<Updater>,
    release: Release,
    cx: &mut AsyncApp,
) -> Result<(), Error> {
    let bundle = installable()?;
    allows(cx.update(|cx| crate::shows::close_check(store, cx)).await)?;
    let failed = |error: Detail| Error::from(AppError::UpdateInstallFailed { error });
    // Progress from the download's thread, the bytes at the end.
    let (progress_tx, progress) = async_channel::unbounded::<Option<u8>>();
    let url = release.url.clone();
    let download = off_thread(move || {
        let mut last = None;
        net::download(&url, |done, total| {
            let percent = total.filter(|total| *total > 0).map(|total| (done * 100 / total).min(100) as u8);
            if percent != last {
                last = percent;
                let _ = progress_tx.try_send(percent);
            }
        })
    });
    let shown = {
        let updater = updater.clone();
        let mut cx = cx.clone();
        async move {
            while let Ok(percent) = progress.recv().await {
                Updater::set(&updater, UpdateState::Installing(percent), &mut cx);
            }
        }
    };
    let (bytes, ()) = futures_join(download, shown).await;
    let bytes = bytes.unwrap_or_else(|| Err(Detail::text(""))).map_err(failed)?;
    release::verify(&bytes, &release.signature, &release.version).map_err(failed)?;
    Updater::set(updater, UpdateState::Installing(None), cx);
    // Meanwhile a cue may have started or show mode been locked.
    allows(cx.update(|cx| crate::shows::close_check(store, cx)).await)?;
    // The program ends for the installer: what is still queued goes to disk first.
    flush(store, cx).await?;
    let version = release.version.clone();
    let program = cx
        .background_executor()
        .spawn(async move { install::run(bundle, &version, &bytes) })
        .await
        .map_err(failed)?;
    if let Some(program) = program {
        // The system may have asked for the password for as long as the operator liked. The show is looked at last, so
        // nothing lies between that and the end.
        let flushed = flush(store, cx).await;
        let check = cx.update(|cx| crate::shows::close_check(store, cx)).await;
        if !restarts(flushed.and_then(|()| allows(check)), || install::start(&program)) {
            cx.update(|cx| leave_for_next_start(store, updater, release.version, cx));
            return Ok(());
        }
    }
    // The new version waits for this one to end (`wait_for_previous`); ended as a quit does, from the main thread.
    cx.update(|cx| cx.quit());
    Ok(())
}

/// With the new version in place: starts it if this program may end for it (`ready`). Whether it did.
fn restarts(ready: Result<(), Error>, start: impl FnOnce() -> std::io::Result<()>) -> bool {
    if ready.is_err() {
        return false;
    }
    match start() {
        Ok(()) => true,
        Err(error) => {
            eprintln!("could not start the new version: {error}");
            false
        }
    }
}

/// Both futures to their end (the download, and showing its progress until its sender is gone).
async fn futures_join<A, B>(a: impl Future<Output = A>, b: impl Future<Output = B>) -> (A, B) {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let (mut out_a, mut out_b) = (None, None);
    std::future::poll_fn(|cx| {
        if out_a.is_none()
            && let std::task::Poll::Ready(value) = a.as_mut().poll(cx)
        {
            out_a = Some(value);
        }
        if out_b.is_none()
            && let std::task::Poll::Ready(value) = b.as_mut().poll(cx)
        {
            out_b = Some(value);
        }
        if out_a.is_some() && out_b.is_some() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    (out_a.expect("polled to the end"), out_b.expect("polled to the end"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(locked: bool, running: usize, imports: usize, dirty: bool) -> Option<CloseCheck> {
        Some(CloseCheck { show_mode: true, show_mode_locked: locked, dirty, running, imports })
    }

    #[test]
    fn refuses_while_the_show_could_be_disturbed() {
        let refused = |reason: AppError| Err(Error::from(reason));
        assert_eq!(allows(check(false, 0, 0, false)), Ok(()));
        assert_eq!(allows(None), Ok(()));
        assert_eq!(allows(check(true, 0, 0, false)), refused(AppError::UpdateLocked));
        assert_eq!(allows(check(false, 1, 0, false)), refused(AppError::UpdateBusy));
        assert_eq!(allows(check(false, 0, 2, false)), refused(AppError::UpdateBusy));
        assert_eq!(allows(check(false, 0, 0, true)), refused(AppError::UpdateUnsaved));
    }

    /// A cue started while the system asked for the password keeps the new version from starting.
    #[test]
    fn the_new_version_starts_only_if_the_show_is_still_idle() {
        let restarted = |check: Option<CloseCheck>| {
            let mut started = false;
            let ends = restarts(allows(check), || {
                started = true;
                Ok(())
            });
            assert_eq!(ends, started, "ends only for a version that starts");
            ends
        };
        assert!(restarted(check(false, 0, 0, false)));
        assert!(!restarted(check(false, 1, 0, false)), "a cue runs");
        assert!(!restarted(check(true, 0, 0, false)), "show mode was locked");
        assert!(!restarted(check(false, 0, 0, true)), "the show was changed");
        assert!(!restarts(Ok(()), || Err(std::io::ErrorKind::NotFound.into())), "nothing to end for");
    }

    /// A version waiting for the next start is told once and not offered or installed again; a newer one is.
    #[gpui_kit::test]
    fn an_installed_version_is_not_offered_again(cx: &mut gpui_kit::TestAppContext) {
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(jq_backend::channel::Backend::new(tx), None));
        let release = |version: &str| Release {
            version: version.to_owned(),
            url: String::new(),
            signature: String::new(),
        };
        let updater = cx.update(Updater::global);
        updater.update(cx, |this, _| this.found(Some(release("9.9.8"))));
        cx.update(|cx| leave_for_next_start(&store, &updater, "9.9.8".into(), cx));
        let notice = store.read_with(cx, |store, _| store.notices.shown()[0].text());
        assert_eq!(notice, crate::i18n::t!("update.installed", version = "9.9.8"));
        updater.update(cx, |this, _| {
            assert_eq!(this.state, UpdateState::Installed("9.9.8".into()));
            assert_eq!(this.pending, None, "nothing to install");
            assert_eq!(this.installed.as_deref(), Some("9.9.8"), "what the next check compares with");
            // The next check finds nothing newer.
            assert_eq!(this.found(None), None);
            assert_eq!(this.state, UpdateState::Installed("9.9.8".into()));
            assert_eq!(this.found(Some(release("9.9.9"))), Some("9.9.9".into()));
            assert_eq!(this.state, UpdateState::Available("9.9.9".into()));
        });
    }

    #[test]
    fn a_build_of_its_own_cannot_install() {
        let portable = crate::paths::portable();
        let reason = if portable { AppError::UpdatePortable } else { AppError::UpdateNotBundled };
        assert_eq!(installable().err(), Some(reason.into()));
    }

    #[gpui_kit::test]
    fn installing_without_a_check_is_refused(cx: &mut gpui_kit::TestAppContext) {
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(jq_backend::channel::Backend::new(tx), None));
        cx.update(|cx| install(&store, cx));
        let state = cx.update(|cx| Updater::global(cx).read(cx).state.clone());
        // A build of its own is refused before anything else.
        let UpdateState::Failed(error) = state else { panic!("{state:?}") };
        assert_eq!(error, AppError::UpdateNotBundled.into());
    }

    /// A second click on "Install and restart" leaves the first one's run alone.
    #[gpui_kit::test]
    fn installing_twice_goes_on_with_the_first(cx: &mut gpui_kit::TestAppContext) {
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(jq_backend::channel::Backend::new(tx), None));
        cx.update(|cx| {
            let updater = Updater::global(cx);
            updater.update(cx, |this, _| this.state = UpdateState::Installing(Some(40)));
            install(&store, cx);
            assert_eq!(updater.read(cx).state, UpdateState::Installing(Some(40)));
        });
    }
}
