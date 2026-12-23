//! Starts the real show thread (`jq-backend`) and brings its events to the UI
//! thread. The sink runs on the show thread, so it only stores the newest
//! frame and wakes the UI; it never waits for it (the show goes on if the UI
//! hangs). Several states between two UI frames collapse into the last one.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jq_backend::backend::{self, EventSink, RuntimeState, Services, ShowEvent};
use jq_backend::channel::Backend;
use jq_backend::language::{self, LanguageInfo};
use jq_backend::library::{Libraries, LibrariesView};
use jq_backend::recent::RecentShows;
use jq_backend::remote::{self, Hub};
use jq_backend::startup;
use jq_backend::writer::Writer;
use jq_core::keys::ControlAction;
use jq_core::{LocalSettings, NewShowOptions, Notice, PeakCache};

/// What arrived since the UI last looked.
#[derive(Default)]
pub struct Inbox {
    pub show: Option<ShowEvent>,
    /// The newest state and when it came, which is when it was right.
    pub state: Option<(RuntimeState, Instant)>,
    pub notices: Vec<Notice>,
    /// MIDI controls pressed for actions on the selected cue, in order.
    pub controls: Vec<ControlAction>,
    /// OSC messages about the selected cues, in order.
    pub osc: Vec<jq_core::osc::Message>,
    /// The language changed (`jq_i18n::language` has the new one).
    pub language: bool,
    /// The web remote's server and devices changed.
    pub remote: Option<remote::RemoteStatus>,
    /// The show opened at start that could not be opened, for the start screen to offer.
    pub offer: Option<PathBuf>,
    /// The cue libraries or their preferences changed (the `libraries` event).
    pub libraries: Option<LibrariesView>,
}

/// Shared between the show thread (writes) and the UI (takes).
pub struct Mailbox {
    inbox: Mutex<Inbox>,
    wake: async_channel::Sender<()>,
}

impl Mailbox {
    pub fn take(&self) -> Inbox {
        self.inbox.lock().map(|mut inbox| std::mem::take(&mut *inbox)).unwrap_or_default()
    }

    fn put(&self, store: impl FnOnce(&mut Inbox)) {
        if let Ok(mut inbox) = self.inbox.lock() {
            store(&mut inbox);
        }
        // Full: a wake-up is already pending, which takes this one along.
        let _ = self.wake.try_send(());
    }
}

struct Sink(Arc<Mailbox>);

impl EventSink for Sink {
    fn show(&self, event: ShowEvent) {
        self.0.put(|inbox| inbox.show = Some(event));
    }

    fn state(&self, state: &RuntimeState) {
        let at = Instant::now();
        let owned = state.clone();
        self.0.put(|inbox| inbox.state = Some((owned, at)));
    }

    /// Nothing shows them yet.
    fn meters(&self, _: Vec<jq_core::BusMeter>) {}

    fn notice(&self, notice: Notice) {
        self.0.put(|inbox| inbox.notices.push(notice));
    }

    fn control(&self, action: ControlAction) {
        self.0.put(|inbox| inbox.controls.push(action));
    }

    fn osc_on_selected(&self, message: jq_core::osc::Message) {
        self.0.put(|inbox| inbox.osc.push(message));
    }

    fn language(&self, _: &LanguageInfo) {
        self.0.put(|inbox| inbox.language = true);
    }
}

pub struct Started {
    pub backend: Backend,
    pub mailbox: Arc<Mailbox>,
    pub wake: async_channel::Receiver<()>,
    /// The peak cache the show thread uses too (waveforms).
    pub peaks: Arc<PeakCache>,
    /// The web remote's devices.
    pub registry: remote::Registry,
    /// The settings and autosave writes, flushed before the program ends.
    pub writer: Writer,
    /// The last show, for the start screen to offer.
    pub offer: Option<PathBuf>,
    /// The cue libraries, shared with the show thread.
    pub libraries: Arc<Libraries>,
    /// The shows opened last, shared with the show thread.
    pub recent: Arc<RecentShows>,
    /// The config folder (settings, libraries, the main window's place), if the system has one.
    pub config: Option<PathBuf>,
    /// The setting to look for an update a while after the start.
    pub check_updates: bool,
    /// How the last new show was created, for a new one before any show is open.
    pub new_show: NewShowOptions,
    /// The remote devices' rendered previews, deleted when the program ends.
    pub previews: Arc<remote::render::Previews>,
}

/// Starts the show thread like the app's setup does, and opens the show given on the command line (`cli`) or the last
/// one as the settings say ([`startup::plan`]); a show that cannot be opened is an error notice and offered on the
/// start screen. The show is open before anything sent after this is answered.
pub fn start(cli: Option<PathBuf>) -> Started {
    let config = crate::paths::config_dir();
    let settings_file = backend::settings_file(config.as_deref());
    let general = LocalSettings::load_general(&settings_file).unwrap_or_default();
    language::apply(&general.language);
    let cache = crate::paths::cache_dir();
    let peaks = Arc::new(match &cache {
        Some(dir) => PeakCache::new(dir.join("peaks")),
        None => PeakCache::disabled(),
    });
    // What a crash left behind and peaks of files long gone; off the start's path.
    let cleaning = peaks.clone();
    let _ = std::thread::Builder::new().name("jq-peaks-clean".into()).spawn(move || cleaning.clean_up());
    let previews = Arc::new(remote::render::Previews::new(
        cache.unwrap_or_else(std::env::temp_dir).join(remote::PREVIEWS_DIR),
    ));
    let (writer, writes) = Writer::spawn();
    let hub = Hub::default();
    let (wake_tx, wake) = async_channel::bounded(1);
    let mailbox = Arc::new(Mailbox { inbox: Mutex::default(), wake: wake_tx });
    // Before the show thread, whose sessions insert cues from them; changes go to the UI.
    let changed: jq_backend::library::OnChange = {
        let mailbox = mailbox.clone();
        Box::new(move |view| mailbox.put(|inbox| inbox.libraries = Some(view)))
    };
    let libraries = Arc::new(Libraries::load(
        config.as_ref().map(|dir| dir.join("libraries")),
        Some(writer.clone()),
        Some(changed),
    ));
    let notify: remote::Notify = {
        let mailbox = mailbox.clone();
        Arc::new(move |notice: Notice| mailbox.put(|inbox| inbox.notices.push(notice)))
    };
    // The devices let in, kept in the config folder; changes go to the UI.
    let registry = {
        let file = config.as_deref().unwrap_or(std::path::Path::new(".")).join(remote::CLIENTS_FILE);
        let stored = remote::clients::load(&file);
        let changed = {
            let mailbox = mailbox.clone();
            move |status: &remote::RemoteStatus| {
                let status = status.clone();
                mailbox.put(|inbox| inbox.remote = Some(status));
            }
        };
        let store = {
            let writer = writer.clone();
            move |clients: Vec<remote::clients::StoredClient>| {
                let path = file.clone();
                writer.submit(Some(jq_backend::writer::Key::new(path.clone(), "remote")), move || {
                    remote::clients::save(&path, &clients)
                        .map_err(|e| Notice::RemoteClientsNotSaved { error: e.into() })
                });
            }
        };
        let joined = {
            let notify = notify.clone();
            move |name: &str| notify(Notice::RemoteJoinRequest { name: name.to_owned() })
        };
        remote::Registry::new(stored, changed, store, joined)
    };
    let remote = {
        let hub = hub.clone();
        let registry = registry.clone();
        let previews = previews.clone();
        move |backend| {
            let shared = remote::server::Shared {
                backend,
                hub,
                registry,
                assets: Arc::new(web_asset),
                instance: jq_backend::random::random_hex(8),
                language: Arc::new(language::current),
                previews,
                limits: remote::connections::Limits::default(),
            };
            remote::Remote::new(shared, notify)
        }
    };
    let recent = Arc::new(RecentShows::load(config.as_deref(), writer.clone(), general.last_show.as_deref()));
    let services = Services {
        settings_file: settings_file.clone(),
        peaks: peaks.clone(),
        writer: writer.clone(),
        libraries: libraries.clone(),
        recent: recent.clone(),
        hub,
    };
    let tx = backend::spawn(Sink(mailbox.clone()), services, writes, remote);
    let plan = startup::plan(&settings_file, &writer, &tx, cli).unwrap_or_else(|e| {
        eprintln!("start-up: {e}");
        startup::Plan::default()
    });
    if let Some(path) = plan.open {
        let failed = mailbox.clone();
        let opened = startup::open(&tx, path, move |notice, path| {
            failed.put(|inbox| {
                inbox.notices.push(notice);
                inbox.offer.get_or_insert(path);
            });
        });
        if let Err(e) = opened {
            eprintln!("start-up: {e}");
        }
    }
    Started {
        backend: Backend::new(tx),
        mailbox,
        wake,
        peaks,
        registry,
        writer,
        offer: plan.offer,
        libraries,
        recent,
        config,
        check_updates: general.check_updates,
        new_show: general.new_show,
        previews,
    }
}

/// The built remote page (`npm run build` in `remote/`): in a release build inside the program file (the packaging
/// builds the page first; without it the remote serves nothing), in a development build read from the folder.
#[derive(rust_embed::RustEmbed)]
#[folder = "../../remote/dist"]
#[allow_missing = true]
struct WebDist;

/// A file of the web remote's page (`index.html`, `assets/…`): in a development build from the Vite dev server
/// first, which has the current page; else from the built page.
fn web_asset(path: &str) -> Option<remote::server::Asset> {
    #[cfg(debug_assertions)]
    if let Some(asset) = remote::server::dev_server_asset(path) {
        return Some(asset);
    }
    // Only files inside the folder.
    if path.split(['/', '\\']).any(|part| part == ".." || part.contains(':')) {
        return None;
    }
    let file = WebDist::get(path)?;
    Some(remote::server::Asset { bytes: file.data.into_owned(), mime: mime_of(path).to_owned() })
}

/// The type of a web file by its extension.
fn mime_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_built_remote_page_and_nothing_outside() {
        // Without the dev server (or a build), the page may be missing; what is there is typed by extension.
        if let Some(page) = web_asset("index.html") {
            assert!(!page.bytes.is_empty());
        }
        assert_eq!(mime_of("assets/remote-1a2b.js"), "text/javascript; charset=utf-8");
        assert_eq!(mime_of("remote.webmanifest"), "application/manifest+json");
        assert!(web_asset("../Cargo.toml").is_none());
        assert!(web_asset(r"assets/..\..\Cargo.toml").is_none());
        assert!(web_asset("C:/Windows/win.ini").is_none());
    }
}
