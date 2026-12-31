//! Starts the real show thread (`jq-backend`) and brings its events to the UI
//! thread. The sink runs on the show thread, so it only stores the newest
//! frame and wakes the UI; it never waits for it (the show goes on if the UI
//! hangs). Several states between two UI frames collapse into the last one.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jq_backend::backend::{self, EventSink, RuntimeState, Services, ShowEvent};
use jq_backend::channel::Backend;
use jq_backend::displays::EffectDisplay;
use jq_backend::language::{self, LanguageInfo};
use jq_backend::library::{Libraries, LibrariesView};
use jq_backend::recent::RecentShows;
use jq_backend::remote::{self, Hub};
use jq_backend::session::WorkingEvent;
use jq_backend::startup;
use jq_backend::writer::Writer;
use jq_core::keys::ControlAction;
use jq_core::{LevelMeter, LocalSettings, Meters, NewShowOptions, Notice, PeakCache};

/// What arrived since the UI last looked.
#[derive(Default)]
pub struct Inbox {
    pub show: Option<ShowEvent>,
    /// The newest state and when it came, which is when it was right.
    pub state: Option<(RuntimeState, Instant)>,
    /// The newest of each working copy that is open or was closed, in their order.
    pub working: Vec<WorkingEvent>,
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
    /// The peaks for the meters, apart from the inbox: they wake only what draws the meters.
    meters: Mutex<Meters>,
    wake_meters: async_channel::Sender<()>,
    /// The newest of each display of an effect, apart as well.
    displays: Mutex<Vec<EffectDisplay>>,
    wake_displays: async_channel::Sender<()>,
}

/// What tells that something is in a [`Mailbox`]: in the inbox, among the meters and among the displays.
struct Woken {
    inbox: async_channel::Receiver<()>,
    meters: async_channel::Receiver<()>,
    displays: async_channel::Receiver<()>,
}

impl Mailbox {
    /// An empty one.
    fn new() -> (Self, Woken) {
        let (wake, inbox) = async_channel::bounded(1);
        let (wake_meters, meters) = async_channel::bounded(1);
        let (wake_displays, displays) = async_channel::bounded(1);
        let mailbox = Self {
            inbox: Mutex::default(),
            wake,
            meters: Mutex::default(),
            wake_meters,
            displays: Mutex::default(),
            wake_displays,
        };
        (mailbox, Woken { inbox, meters, displays })
    }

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

    /// The loudest of each meter since the last call. The end of a signal comes by itself after its peak: it wakes again.
    pub fn take_meters(&self) -> Vec<LevelMeter> {
        let Ok(mut meters) = self.meters.lock() else { return Vec::new() };
        let taken = meters.take();
        let more = meters.is_due();
        drop(meters);
        if more {
            let _ = self.wake_meters.try_send(());
        }
        taken
    }

    /// What came for the displays since the last call, the newest of each.
    pub fn take_displays(&self) -> Vec<EffectDisplay> {
        self.displays.lock().map(|mut displays| std::mem::take(&mut *displays)).unwrap_or_default()
    }

    fn put_displays(&self, new: Vec<EffectDisplay>) {
        let Ok(mut displays) = self.displays.lock() else { return };
        for display in new {
            match displays.iter_mut().find(|known| known.of == display.of) {
                Some(known) => *known = display,
                None => displays.push(display),
            }
        }
        drop(displays);
        let _ = self.wake_displays.try_send(());
    }

    fn put_meters(&self, new: &[LevelMeter]) {
        let Ok(mut meters) = self.meters.lock() else { return };
        for meter in new {
            meters.add_meter(meter);
        }
        let due = meters.is_due();
        drop(meters);
        if due {
            let _ = self.wake_meters.try_send(());
        }
    }
}

struct Sink(Arc<Mailbox>);

impl EventSink for Sink {
    fn show(&self, event: ShowEvent) {
        self.0.put(|inbox| inbox.show = Some(event));
    }

    fn working(&self, event: WorkingEvent) {
        self.0.put(|inbox| match inbox.working.iter_mut().find(|known| known.id == event.id) {
            Some(known) => *known = event,
            None => inbox.working.push(event),
        });
    }

    fn state(&self, state: &RuntimeState) {
        let at = Instant::now();
        let owned = state.clone();
        self.0.put(|inbox| inbox.state = Some((owned, at)));
    }

    fn meters(&self, meters: Vec<LevelMeter>) {
        self.0.put_meters(&meters);
    }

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
    /// Wakes for [`Mailbox::take_meters`].
    pub wake_meters: async_channel::Receiver<()>,
    /// Wakes for [`Mailbox::take_displays`].
    pub wake_displays: async_channel::Receiver<()>,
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
    pub previews: Arc<remote::Previews>,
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
    let previews =
        Arc::new(remote::Previews::new(cache.unwrap_or_else(std::env::temp_dir).join(remote::PREVIEWS_DIR)));
    let (writer, writes) = Writer::spawn();
    let hub = Hub::default();
    let (mailbox, woken) = Mailbox::new();
    let mailbox = Arc::new(mailbox);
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
        let mailbox = mailbox.clone();
        let changed = move |status: &remote::RemoteStatus| {
            let status = status.clone();
            mailbox.put(|inbox| inbox.remote = Some(status));
        };
        let folder = config.as_deref().unwrap_or(std::path::Path::new("."));
        remote::Registry::kept_in(folder, &writer, changed, notify.clone())
    };
    let remote = {
        let hub = hub.clone();
        let registry = registry.clone();
        let previews = previews.clone();
        move |backend| {
            let shared = remote::Shared::new(backend, hub, registry, Arc::new(web_asset), previews);
            remote::Remote::new(shared, notify)
        }
    };
    let recent = Arc::new(RecentShows::load(config.as_deref(), writer.clone()));
    let services = Services {
        settings_file: settings_file.clone(),
        peaks: peaks.clone(),
        writer: writer.clone(),
        libraries: libraries.clone(),
        recent: recent.clone(),
        hub,
        inputs: Arc::new(jq_backend::session::SystemInputs),
        displays: {
            let mailbox = mailbox.clone();
            Arc::new(move |shown| mailbox.put_displays(shown))
        },
        redundancy: jq_backend::redundancy::Services {
            file: config.as_deref().unwrap_or(std::path::Path::new(".")).join("redundancy.json"),
            copies: crate::paths::data_dir().unwrap_or_else(|| ".".into()).join("redundancy"),
            opener: Arc::new(jq_backend::redundancy::Tcp),
        },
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
        wake: woken.inbox,
        wake_meters: woken.meters,
        wake_displays: woken.displays,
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
fn web_asset(path: &str) -> Option<remote::Asset> {
    #[cfg(debug_assertions)]
    if let Some(asset) = remote::dev_server_asset(path) {
        return Some(asset);
    }
    // Only files inside the folder.
    if path.split(['/', '\\']).any(|part| part == ".." || part.contains(':')) {
        return None;
    }
    let file = WebDist::get(path)?;
    Some(remote::Asset { bytes: file.data.into_owned(), mime: mime_of(path).to_owned() })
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
    use jq_backend::session::{WorkingEnd, WorkingId};

    use super::*;

    /// Meters the UI has not taken yet become one, the loudest; a signal's end is taken after its peak and wakes for
    /// itself. Nothing of it touches the inbox.
    #[test]
    fn meters_are_merged_and_their_end_is_told_after_the_peak() {
        let (mailbox, Woken { inbox: woken, meters: meters_woken, .. }) = Mailbox::new();
        let sink = Sink(Arc::new(mailbox));
        let meter = |left: f32, right: f32| LevelMeter {
            of: jq_core::MeterOf::Bus("main".into()),
            left,
            right,
            down: false,
        };
        sink.meters(vec![meter(0.0, 0.0)]);
        assert!(meters_woken.try_recv().is_err(), "silent all along");
        sink.meters(vec![meter(0.5, 0.1)]);
        sink.meters(vec![meter(0.2, 0.3)]);
        sink.meters(vec![meter(0.0, 0.0)]);
        assert!(meters_woken.try_recv().is_ok());
        assert!(meters_woken.try_recv().is_err(), "one wake-up for all of it");
        assert_eq!(sink.0.take_meters(), [meter(0.5, 0.3)]);
        assert!(meters_woken.try_recv().is_ok(), "the end is still to come");
        assert_eq!(sink.0.take_meters(), [meter(0.0, 0.0)]);
        assert!(meters_woken.try_recv().is_err());
        assert_eq!(sink.0.take_meters(), []);
        assert!(woken.try_recv().is_err(), "the store is not woken");
    }

    /// Of a working copy only the newest counts, but that one is over is told beside the next one.
    #[test]
    fn the_newest_of_each_working_copy_is_kept() {
        let (mailbox, _woken) = Mailbox::new();
        let sink = Sink(Arc::new(mailbox));
        let event = |id, revision, end| WorkingEvent { id, revision, shown: Err(end) };
        let ids = [WorkingId::unique(), WorkingId::unique()];
        sink.working(event(ids[0], 1, WorkingEnd::CueGone));
        sink.working(event(ids[0], 2, WorkingEnd::Closed));
        sink.working(event(ids[1], 3, WorkingEnd::Closed));
        let taken: Vec<_> = sink.0.take().working.iter().map(|event| (event.id, event.revision)).collect();
        assert_eq!(taken, [(ids[0], 2), (ids[1], 3)]);
        assert!(sink.0.take().working.is_empty());
    }

    /// Of a display only the newest counts, also if that is that nothing is heard any more.
    #[test]
    fn displays_the_program_has_not_taken_are_replaced() {
        let (mailbox, woken) = Mailbox::new();
        let of = |bus: &str| jq_core::MeterOf::Bus(bus.into());
        let display = |bus: &str, level: Option<f32>| EffectDisplay {
            of: of(bus),
            shown: level.map(|level| jq_backend::displays::Shown::Level([level; 2])),
        };
        mailbox.put_displays(vec![display("one", Some(0.5)), display("two", Some(0.5))]);
        mailbox.put_displays(vec![display("one", None)]);
        assert!(woken.displays.try_recv().is_ok() && woken.displays.try_recv().is_err());
        assert_eq!(mailbox.take_displays(), [display("one", None), display("two", Some(0.5))]);
        assert_eq!(mailbox.take_displays(), []);
        assert!(woken.inbox.try_recv().is_err() && woken.meters.try_recv().is_err());
    }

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
