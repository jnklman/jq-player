//! Starts the real show thread (`jq-backend`) and brings its events to the UI
//! thread. The sink runs on the show thread, so it only stores the newest
//! frame and wakes the UI; it never waits for it (the show goes on if the UI
//! hangs). Several states between two UI frames collapse into the last one.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use jq_backend::backend::{self, EventSink, Request, Services};
use jq_backend::channel::Backend;
use jq_backend::language::{self, LanguageInfo};
use jq_backend::library::Libraries;
use jq_backend::remote::{self, Hub};
use jq_backend::writer::Writer;
use jq_core::{LocalSettings, Notice, PeakCache};
use serde_json::value::RawValue;

/// What arrived since the UI last looked.
#[derive(Default)]
pub struct Inbox {
    pub show: Option<Box<RawValue>>,
    pub state: Option<serde_json::Value>,
    /// Notices as the UI would get them (`Notice::sent`), as JSON.
    pub notices: Vec<serde_json::Value>,
    /// The language changed (`jq_i18n::language` has the new one).
    pub language: bool,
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
    fn show(&self, event: &RawValue) {
        let owned = event.to_owned();
        self.0.put(|inbox| inbox.show = Some(owned));
    }

    fn state(&self, state: &serde_json::Value) {
        let owned = state.clone();
        self.0.put(|inbox| inbox.state = Some(owned));
    }

    fn notice(&self, notice: &Notice) {
        let sent = serde_json::to_value(notice.sent()).unwrap_or_default();
        self.0.put(|inbox| inbox.notices.push(sent));
    }

    fn language(&self, _: &LanguageInfo) {
        self.0.put(|inbox| inbox.language = true);
    }
}

/// The app's folders as the WebView app has them (Tauri: `<base>/jq-player`),
/// so both use the same settings and peak cache.
fn app_dir(base: Option<PathBuf>) -> Option<PathBuf> {
    base.map(|dir| dir.join("jq-player"))
}

pub struct Started {
    pub backend: Backend,
    pub mailbox: Arc<Mailbox>,
    pub wake: async_channel::Receiver<()>,
    /// The peak cache the show thread uses too (waveforms).
    pub peaks: Arc<PeakCache>,
}

/// Starts the show thread like the app's setup does (without the startup
/// crash guard and with the web remote's page left out).
pub fn start() -> Started {
    let config = app_dir(dirs::config_dir());
    let settings_file = backend::settings_file(config.as_deref());
    language::apply(&LocalSettings::load_general(&settings_file).unwrap_or_default().language);
    let peaks = Arc::new(match app_dir(dirs::cache_dir()) {
        Some(dir) => PeakCache::new(dir.join("peaks")),
        None => PeakCache::disabled(),
    });
    let (writer, writes) = Writer::spawn();
    let libraries = Arc::new(Libraries::load(
        config.as_ref().map(|dir| dir.join("libraries")),
        Some(writer.clone()),
        None,
    ));
    let hub = Hub::default();
    let (wake_tx, wake) = async_channel::bounded(1);
    let mailbox = Arc::new(Mailbox { inbox: Mutex::default(), wake: wake_tx });
    let notify: remote::Notify = {
        let mailbox = mailbox.clone();
        Arc::new(move |notice: Notice| {
            let sent = serde_json::to_value(notice.sent()).unwrap_or_default();
            mailbox.put(|inbox| inbox.notices.push(sent));
        })
    };
    let remote = {
        let hub = hub.clone();
        let stored = Vec::new();
        let registry = remote::Registry::new(stored, |_: &remote::RemoteStatus| {}, |_| {}, |_: &str| {});
        let cache = app_dir(dirs::cache_dir()).unwrap_or_else(std::env::temp_dir);
        let previews = Arc::new(remote::render::Previews::new(cache.join(remote::PREVIEWS_DIR)));
        move |backend| {
            let shared = remote::server::Shared {
                backend,
                hub,
                registry,
                assets: Arc::new(|_: &str| None),
                instance: remote::clients::random_hex(8),
                language: Arc::new(|| serde_json::to_value(language::current()).unwrap_or_default()),
                previews,
            };
            remote::Remote::new(shared, notify)
        }
    };
    let services = Services { settings_file, peaks: peaks.clone(), writer, libraries, hub };
    let tx = backend::spawn(Sink(mailbox.clone()), services, writes, remote);
    Started { backend: Backend::new(tx), mailbox, wake, peaks }
}

/// Opens `path` and waits for it (as the app does with a show on the command line).
pub fn open(backend: &Backend, path: PathBuf) -> Result<(), serde_json::Value> {
    let (reply, opened) = mpsc::channel();
    let gone = || serde_json::json!({ "kind": "thread_ended" });
    backend.send(Request::Open(path, reply)).map_err(|_| gone())?;
    match opened.recv() {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(serde_json::to_value(&e).unwrap_or_default()),
        Err(_) => Err(gone()),
    }
}
