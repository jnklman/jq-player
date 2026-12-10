//! Self-update from the latest GitHub release (`latest.json`, `scripts/updater-manifest.mjs`), as the Tauri builds'
//! updater did it, so copies installed by either update from the same releases. Only ever on the operator's request:
//! the check is a button in the About dialog (or, with the setting `check_updates`, a look a while after the start,
//! which shows an info notice leading there), and installing is refused while a show could be disturbed, because the
//! program ends for it. Idle show mode allows it; a locked one does not.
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
    /// Worded by `errors.rs`.
    Failed(Error),
}

/// The update state and the release the last check found, which installing takes (a failed install keeps it, so a
/// retry needs no new check).
pub struct Updater {
    pub state: UpdateState,
    pending: Option<Release>,
}

struct Global_(Entity<Updater>);

impl Global for Global_ {}

impl Updater {
    /// The program's updater, made the first time it is asked for.
    pub fn global(cx: &mut App) -> Entity<Updater> {
        if let Some(global) = cx.try_global::<Global_>() {
            return global.0.clone();
        }
        let updater = cx.new(|_| Updater { state: UpdateState::Idle, pending: None });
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
    cx.spawn(async move |cx| {
        let found = off_thread(|| {
            let json = net::manifest()?;
            release::newer(&json, env!("CARGO_PKG_VERSION"), &targets())
        })
        .await
        .unwrap_or_else(|| Err(Detail::text("")));
        match found {
            Ok(release) => {
                let version = release.as_ref().map(|release| release.version.clone());
                updater.update(cx, |this, cx| {
                    this.state = version.clone().map_or(UpdateState::Current, UpdateState::Available);
                    this.pending = release;
                    cx.notify();
                });
                version
            }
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
                ("update.notice_action", Link::About),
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

/// Downloads and installs the release the last check found, then the program ends and the new version starts.
/// Checked before the download and again right before installing, since the download takes a while: the
/// show, and that what is still queued is on disk.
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
    crate::shows::queue_pending(store, cx).await;
    if let Some(writer) = store.read_with(cx, |store, _| store.writer()) {
        let flushed = cx.background_executor().spawn(async move { writer.flush(FLUSH_TIMEOUT) }).await;
        if !flushed {
            return Err(AppError::UpdateWritesPending.into());
        }
    }
    let version = release.version.clone();
    cx.background_executor()
        .spawn(async move { install::run(bundle, &version, &bytes) })
        .await
        .map_err(failed)?;
    // The new version waits for this one to end (`wait_for_previous`); ended as a quit does, from the main thread.
    cx.update(|cx| cx.quit());
    Ok(())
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
