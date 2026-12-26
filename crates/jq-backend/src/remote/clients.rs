//! The devices that asked to join, and what each may do. A device asks with
//! a name and gets a random token (as a cookie); the host lets it in to
//! watch or to operate, changes that, or removes it. A device that operates
//! may bind keys of its own (else it has the host's) and arrange the
//! soundboard for itself (`boards.rs`), and the host may let a device preview
//! cues (see `render.rs`). Let-in devices are
//! kept (by the hash of their token, never the token itself) and known again
//! after a restart; requests not answered yet are forgotten.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jq_core::Notice;
use jq_core::error::{AppError, Error};
use jq_core::keys::KeyBinding;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::Notify;
use super::boards::{self, BoardChange, OwnBoard};
use super::protocol::{Role, check_remote_keys};
use crate::random::{hex, random_hex};
use crate::writer::{Key, Writer};

/// The let-in devices, in the program's config folder.
const FILE: &str = "remote-clients.json";

/// At most this many join requests in [`JOIN_WINDOW`], and this many waiting
/// for an answer: a stray script on the network must not flood the host.
const MAX_JOINS: usize = 6;
const JOIN_WINDOW: Duration = Duration::from_secs(60);
const MAX_PENDING: usize = 8;
/// A request whose page has been closed for this long (ms) makes room for others.
const REQUEST_KEPT_MS: u64 = 5 * 60 * 1000;
/// Longest device name, in characters.
pub const MAX_NAME: usize = 40;

/// A let-in device as it is kept on disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredClient {
    pub id: String,
    pub name: String,
    /// SHA-256 of its token, hex.
    pub token_hash: String,
    /// `View` or `Control`.
    pub role: Role,
    /// Keys of its own for the show's global actions; `None` = the host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<KeyBinding>>,
    /// May preview cues on the device (who may, can also save the files'
    /// sound); off unless the host allows it.
    #[serde(default)]
    pub preview: bool,
    /// How it has arranged the soundboard, per show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boards: Vec<OwnBoard>,
}

/// What a let-in device has besides its role, as its pages see it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DeviceOptions {
    /// See [`StoredClient::keys`].
    pub keys: Option<Vec<KeyBinding>>,
    /// See [`StoredClient::preview`].
    pub preview: bool,
    /// See [`StoredClient::boards`].
    pub boards: Vec<OwnBoard>,
}

impl StoredClient {
    fn options(&self) -> DeviceOptions {
        DeviceOptions { keys: self.keys.clone(), preview: self.preview, boards: self.boards.clone() }
    }
}

/// A device as the host's settings list it (the `remote` event).
#[derive(Clone, Debug, PartialEq)]
pub struct ClientInfo {
    pub id: String,
    pub name: String,
    pub role: Role,
    /// Open connections (a device may have the page open twice).
    pub connected: usize,
    /// Network address of its last connection.
    pub address: Option<String>,
    /// Milliseconds since 1970 of its last connection or request.
    pub last_seen: Option<u64>,
    /// A request with the name of a device let in before: probably that one
    /// again, with a new token (the host's address changed, cookies
    /// deleted).
    pub known_name: bool,
    /// Its own keys (see `StoredClient::keys`).
    pub keys: Option<Vec<KeyBinding>>,
    /// May preview cues (see `StoredClient::preview`).
    pub preview: bool,
}

/// The server's state and the devices, for the program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteStatus {
    /// Port the server listens on; `None` = off.
    pub listening: Option<u16>,
    /// Why it is not listening although it should.
    pub error: Option<Notice>,
    /// Let-in devices first, then requests, each in the order they came.
    pub clients: Vec<ClientInfo>,
}

/// A connecting device, as its token says.
pub struct Lookup {
    pub id: String,
    pub name: String,
    /// Its role now and later; `None` once it is removed.
    pub role: watch::Receiver<Option<Role>>,
    /// Its own keys and whether it may preview, now and later.
    pub options: watch::Receiver<DeviceOptions>,
}

struct Entry {
    stored: StoredClient,
    pending: bool,
    connected: usize,
    address: Option<String>,
    last_seen: Option<u64>,
    role: watch::Sender<Option<Role>>,
    options: watch::Sender<DeviceOptions>,
}

impl Entry {
    fn new(stored: StoredClient, pending: bool) -> Self {
        let role = watch::Sender::new(Some(stored.role));
        let options = watch::Sender::new(stored.options());
        Self { stored, pending, connected: 0, address: None, last_seen: None, role, options }
    }

    /// A request nobody waits for any more.
    fn is_forgotten(&self, now: u64) -> bool {
        self.pending
            && self.connected == 0
            && self.last_seen.is_none_or(|seen| now.saturating_sub(seen) > REQUEST_KEPT_MS)
    }

    fn lookup(&self) -> Lookup {
        Lookup {
            id: self.stored.id.clone(),
            name: self.stored.name.clone(),
            role: self.role.subscribe(),
            options: self.options.subscribe(),
        }
    }
}

#[derive(Default)]
struct Inner {
    entries: Vec<Entry>,
    joins: VecDeque<Instant>,
    listening: Option<u16>,
    error: Option<Notice>,
}

type Changed = Box<dyn Fn(&RemoteStatus) + Send + Sync>;
type Store = Box<dyn Fn(Vec<StoredClient>) + Send + Sync>;
type Joined = Box<dyn Fn(&str) + Send + Sync>;

/// Shared by the server's connections and the host's commands; locked only
/// briefly, never by the show thread on its way to a GO.
#[derive(Clone)]
pub struct Registry(Arc<Shared>);

struct Shared {
    inner: Mutex<Inner>,
    /// The host is told of every change.
    changed: Changed,
    /// The let-in devices are to be kept (see [`load`]).
    store: Store,
    /// A device asked to join (by name).
    joined: Joined,
}

impl Registry {
    /// The devices kept in `folder`, written there by `writer` when they change; `notify` is told of
    /// those that ask to join.
    pub fn kept_in(
        folder: &Path,
        writer: &Writer,
        changed: impl Fn(&RemoteStatus) + Send + Sync + 'static,
        notify: Notify,
    ) -> Self {
        let file = folder.join(FILE);
        let stored = load(&file);
        let store = {
            let writer = writer.clone();
            move |clients: Vec<StoredClient>| {
                let path = file.clone();
                writer.submit(Some(Key::new(path.clone(), "remote")), move || {
                    save(&path, clients).map_err(|e| Notice::RemoteClientsNotSaved { error: e.into() })
                });
            }
        };
        let joined = move |name: &str| notify(Notice::RemoteJoinRequest { name: name.to_owned() });
        Self::new(stored, changed, store, joined)
    }

    /// With `stored` devices let in; `store` is given those to be kept when they change.
    pub fn new(
        stored: Vec<StoredClient>,
        changed: impl Fn(&RemoteStatus) + Send + Sync + 'static,
        store: impl Fn(Vec<StoredClient>) + Send + Sync + 'static,
        joined: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        let entries =
            stored.into_iter().filter(|c| c.role != Role::Pending).map(|c| Entry::new(c, false)).collect();
        let inner = Inner { entries, ..Inner::default() };
        Self(Arc::new(Shared {
            inner: Mutex::new(inner),
            changed: Box::new(changed),
            store: Box::new(store),
            joined: Box::new(joined),
        }))
    }

    /// A registry that keeps nothing and tells nobody (tests).
    #[cfg(test)]
    pub fn detached() -> Self {
        Self::new(Vec::new(), |_| {}, |_| {}, |_| {})
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while it was held left nothing half-done that matters more
        // than going on.
        self.0.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `change` and tells the host (and the store, if `store`) what
    /// came of it, outside the lock.
    fn update<T>(&self, store: bool, change: impl FnOnce(&mut Inner) -> T) -> T {
        let (result, status, stored) = {
            let mut inner = self.lock();
            let result = change(&mut inner);
            let stored = store.then(|| stored(&inner));
            (result, status(&inner), stored)
        };
        if let Some(stored) = stored {
            (self.0.store)(stored);
        }
        (self.0.changed)(&status);
        result
    }

    pub fn status(&self) -> RemoteStatus {
        status(&self.lock())
    }

    /// Whether the server listens, and why not.
    pub fn set_server(&self, listening: Option<u16>, error: Option<Notice>) {
        self.update(false, |inner| {
            inner.listening = listening;
            inner.error = error;
        });
    }

    /// A device asks to join as `name`: a new request with a new token, or
    /// an error if there were too many lately.
    pub fn join(&self, name: &str, address: Option<String>) -> Result<(String, Lookup), Error> {
        let name = clean_name(name)?;
        let now = Instant::now();
        let result = self.update(false, |inner| {
            while inner.joins.front().is_some_and(|t| now.duration_since(*t) > JOIN_WINDOW) {
                inner.joins.pop_front();
            }
            inner.entries.retain(|e| !e.is_forgotten(now_ms()));
            let pending = inner.entries.iter().filter(|e| e.pending).count();
            if inner.joins.len() >= MAX_JOINS || pending >= MAX_PENDING {
                return Err(AppError::RemoteTooManyRequests.into());
            }
            inner.joins.push_back(now);
            let token = random_hex(32);
            let stored = StoredClient {
                id: random_hex(8),
                name: name.clone(),
                token_hash: hash(&token),
                role: Role::Pending,
                keys: None,
                preview: false,
                boards: Vec::new(),
            };
            let mut entry = Entry::new(stored, true);
            (entry.address, entry.last_seen) = (address, Some(now_ms()));
            let lookup = entry.lookup();
            inner.entries.push(entry);
            Ok((token, lookup))
        });
        if result.is_ok() {
            (self.0.joined)(&name);
        }
        result
    }

    /// The device holding `token`, if it asked or was let in.
    pub fn lookup(&self, token: &str) -> Option<Lookup> {
        let hash = hash(token);
        let inner = self.lock();
        inner.entries.iter().find(|e| e.stored.token_hash == hash).map(Entry::lookup)
    }

    /// A connection of device `id` opened from `address`; closing it is
    /// counted when the guard is dropped.
    pub fn connect(&self, id: &str, address: String) -> Connection {
        self.update(false, |inner| {
            if let Some(entry) = inner.entries.iter_mut().find(|e| e.stored.id == id) {
                entry.connected += 1;
                (entry.address, entry.last_seen) = (Some(address), Some(now_ms()));
            }
        });
        Connection { registry: self.clone(), id: id.to_owned() }
    }

    /// Lets device `id` in as `role` (a request), or changes its role.
    pub fn set_role(&self, id: &str, role: Role) -> Result<(), Error> {
        if role == Role::Pending {
            return Err(AppError::RemoteBadRole.into());
        }
        self.update(true, |inner| {
            let entry =
                inner.entries.iter_mut().find(|e| e.stored.id == id).ok_or(AppError::RemoteUnknownClient)?;
            entry.stored.role = role;
            entry.pending = false;
            entry.role.send_replace(Some(role));
            Ok(())
        })
    }

    /// Gives device `id` keys of its own, or (`None`) the host's again. Only
    /// a let-in device: a request has no say yet.
    pub fn set_keys(&self, id: &str, keys: Option<Vec<KeyBinding>>) -> Result<(), Error> {
        if let Some(keys) = &keys {
            check_remote_keys(keys)?;
        }
        self.change_let_in(id, |stored| stored.keys = keys)
    }

    /// Changes how device `id` has arranged a show's soundboard for itself.
    pub fn arrange_board(&self, id: &str, change: BoardChange) -> Result<(), Error> {
        boards::check(&change)?;
        self.change_let_in(id, |stored| boards::arrange(&mut stored.boards, change))
    }

    /// Lets device `id` preview cues, or no longer.
    pub fn set_preview(&self, id: &str, allowed: bool) -> Result<(), Error> {
        self.change_let_in(id, |stored| stored.preview = allowed)
    }

    /// Whether device `id` is let in and may preview cues.
    pub fn may_preview(&self, id: &str) -> bool {
        self.lock().entries.iter().any(|e| e.stored.id == id && !e.pending && e.stored.preview)
    }

    /// Changes a let-in device (a request has no say yet), keeps it and
    /// tells its pages.
    fn change_let_in(&self, id: &str, change: impl FnOnce(&mut StoredClient)) -> Result<(), Error> {
        self.update(true, |inner| {
            let entry = inner
                .entries
                .iter_mut()
                .find(|e| e.stored.id == id && !e.pending)
                .ok_or(AppError::RemoteUnknownClient)?;
            change(&mut entry.stored);
            let now = entry.stored.options();
            entry.options.send_if_modified(|options| {
                let changed = *options != now;
                *options = now;
                changed
            });
            Ok(())
        })
    }

    /// Removes device `id` (or turns down its request); its connections are
    /// closed and its token is worth nothing from now on.
    pub fn remove(&self, id: &str) -> Result<(), Error> {
        let pending = self.lock().entries.iter().find(|e| e.stored.id == id).map(|e| e.pending);
        let Some(pending) = pending else { return Err(AppError::RemoteUnknownClient.into()) };
        self.update(!pending, |inner| {
            if let Some(at) = inner.entries.iter().position(|e| e.stored.id == id) {
                inner.entries.remove(at).role.send_replace(None);
            }
        });
        Ok(())
    }
}

/// Counts a connection of a device as open while it lives.
pub struct Connection {
    registry: Registry,
    id: String,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.registry.update(false, |inner| {
            if let Some(entry) = inner.entries.iter_mut().find(|e| e.stored.id == self.id) {
                entry.connected = entry.connected.saturating_sub(1);
                entry.last_seen = Some(now_ms());
            }
        });
    }
}

fn status(inner: &Inner) -> RemoteStatus {
    let known = |e: &Entry| {
        e.pending
            && inner.entries.iter().any(|other| {
                !other.pending && other.stored.name.to_lowercase() == e.stored.name.to_lowercase()
            })
    };
    let info = |e: &Entry| ClientInfo {
        id: e.stored.id.clone(),
        name: e.stored.name.clone(),
        role: if e.pending { Role::Pending } else { e.stored.role },
        connected: e.connected,
        address: e.address.clone(),
        last_seen: e.last_seen,
        known_name: known(e),
        keys: e.stored.keys.clone(),
        preview: e.stored.preview,
    };
    let (requests, let_in): (Vec<&Entry>, Vec<&Entry>) = inner.entries.iter().partition(|e| e.pending);
    RemoteStatus {
        listening: inner.listening,
        error: inner.error.clone(),
        clients: let_in.into_iter().chain(requests).map(info).collect(),
    }
}

fn stored(inner: &Inner) -> Vec<StoredClient> {
    inner.entries.iter().filter(|e| !e.pending).map(|e| e.stored.clone()).collect()
}

fn clean_name(name: &str) -> Result<String, Error> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    if name.is_empty() {
        return Err(AppError::RemoteNameMissing.into());
    }
    Ok(name)
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What [`FILE`] holds.
#[derive(Default, Serialize, Deserialize)]
struct File {
    clients: Vec<StoredClient>,
}

/// The let-in devices kept in `path` ([`FILE`]), without those that cannot be read.
fn load(path: &Path) -> Vec<StoredClient> {
    jq_show::files::read_json::<File>(path).clients
}

/// Writes the let-in devices to `path`.
fn save(path: &Path, clients: Vec<StoredClient>) -> Result<(), String> {
    jq_show::files::write_json(path, &File { clients })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    #[test]
    fn requests_nobody_waits_for_make_room() {
        let registry = Registry::new(Vec::new(), |_| {}, |_| {}, |_| {});
        let ids: Vec<_> = (0..3).map(|_| registry.join("Phone", None).unwrap().1.id).collect();
        let _open = registry.connect(&ids[1], "10.0.0.2".into());
        registry.set_role(&ids[2], Role::View).unwrap();
        registry.lock().entries.iter_mut().for_each(|e| e.last_seen = Some(now_ms() - REQUEST_KEPT_MS - 1));
        let new = registry.join("Tablet", None).unwrap().1.id;
        let left: Vec<_> = registry.lock().entries.iter().map(|e| e.stored.id.clone()).collect();
        assert_eq!(left, [ids[1].clone(), ids[2].clone(), new], "one waiting and one let in stay");
    }

    #[test]
    fn a_request_is_let_in_kept_and_known_again() {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let keep = kept.clone();
        let registry = Registry::new(Vec::new(), |_| {}, move |c| *keep.lock().unwrap() = c, |_| {});
        let (token, lookup) = registry.join("  FOH Tablet ", None).unwrap();
        assert_eq!(lookup.name, "FOH Tablet");
        assert_eq!(*lookup.role.borrow(), Some(Role::Pending));
        assert!(kept.lock().unwrap().is_empty(), "requests are not kept");

        registry.set_role(&lookup.id, Role::Control).unwrap();
        assert_eq!(*lookup.role.borrow(), Some(Role::Control), "its connection hears of it");
        let stored = kept.lock().unwrap().clone();
        assert_eq!(stored.len(), 1);
        assert_ne!(stored[0].token_hash, token, "only the hash is kept");

        let again = Registry::new(stored, |_| {}, |_| {}, |_| {});
        let found = again.lookup(&token).unwrap();
        assert_eq!((found.id.as_str(), *found.role.borrow()), (lookup.id.as_str(), Some(Role::Control)));
        assert!(again.lookup("another token").is_none());
    }

    #[test]
    fn a_removed_device_is_cut_off() {
        let registry = Registry::detached();
        let (token, lookup) = registry.join("Phone", None).unwrap();
        registry.set_role(&lookup.id, Role::View).unwrap();
        registry.remove(&lookup.id).unwrap();
        assert_eq!(*lookup.role.borrow(), None);
        assert!(registry.lookup(&token).is_none());
        assert!(registry.remove(&lookup.id).is_err());
    }

    #[test]
    fn joins_are_limited() {
        let registry = Registry::detached();
        for n in 0..MAX_JOINS {
            registry.join(&format!("Device {n}"), None).unwrap();
        }
        assert!(registry.join("One more", None).is_err());
        assert!(Registry::detached().join("   ", None).is_err(), "a name is needed");
    }

    #[test]
    fn the_host_sees_connections_and_known_names() {
        let registry = Registry::detached();
        let (_, old) = registry.join("Tablet", None).unwrap();
        registry.set_role(&old.id, Role::View).unwrap();
        let (_, new) = registry.join("tablet", None).unwrap();
        let connection = registry.connect(&old.id, "10.0.0.7:5000".into());
        let clients = registry.status().clients;
        assert_eq!(clients[0].connected, 1);
        assert_eq!(clients[0].address.as_deref(), Some("10.0.0.7:5000"));
        assert!(!clients[0].known_name);
        assert_eq!(
            (clients[1].id.as_str(), clients[1].role, clients[1].known_name),
            (new.id.as_str(), Role::Pending, true)
        );
        drop(connection);
        assert_eq!(registry.status().clients[0].connected, 0);
    }

    #[test]
    fn a_device_gets_keys_of_its_own() {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let keep = kept.clone();
        let registry = Registry::new(Vec::new(), |_| {}, move |c| *keep.lock().unwrap() = c, |_| {});
        let (_, lookup) = registry.join("Tablet", None).unwrap();
        let f1 = || {
            vec![KeyBinding {
                chord: jq_show::Chord::new("F1", ""),
                action: jq_core::keys::ControlAction::Go,
            }]
        };
        assert!(registry.set_keys(&lookup.id, Some(f1())).is_err(), "not let in yet");
        registry.set_role(&lookup.id, Role::Control).unwrap();
        registry.set_keys(&lookup.id, Some(f1())).unwrap();
        assert_eq!(lookup.options.borrow().keys, Some(f1()), "its connection hears of it");
        assert_eq!(kept.lock().unwrap()[0].keys, Some(f1()));
        assert_eq!(registry.status().clients[0].keys, Some(f1()));
        let preview = vec![KeyBinding {
            chord: jq_show::Chord::new("F2", ""),
            action: jq_core::keys::ControlAction::Preview,
        }];
        assert!(registry.set_keys(&lookup.id, Some(preview)).is_err());
        registry.set_keys(&lookup.id, None).unwrap();
        assert_eq!(lookup.options.borrow().keys, None);

        assert!(!registry.may_preview(&lookup.id), "not unless the host allows it");
        registry.set_preview(&lookup.id, true).unwrap();
        assert!(registry.may_preview(&lookup.id) && lookup.options.borrow().preview);
        assert!(kept.lock().unwrap()[0].preview);
    }

    #[test]
    fn kept_devices_survive_a_round_trip_on_disk() {
        let dir = tempdir("clients");
        let path = dir.join("remote-clients.json");
        let keys = vec![KeyBinding {
            chord: jq_show::Chord::new("F1", ""),
            action: jq_core::keys::ControlAction::Go,
        }];
        let clients = vec![
            StoredClient {
                id: "a".into(),
                name: "A".into(),
                token_hash: "h".into(),
                role: Role::View,
                keys: None,
                preview: false,
                boards: Vec::new(),
            },
            StoredClient {
                id: "b".into(),
                name: "B".into(),
                token_hash: "i".into(),
                role: Role::Control,
                keys: Some(keys),
                preview: true,
                boards: vec![OwnBoard { show: uuid::Uuid::nil(), pages: Default::default() }],
            },
        ];
        save(&path, clients.clone()).unwrap();
        assert_eq!(load(&path), clients);
        assert!(load(&dir.join("missing.json")).is_empty());
        assert!(!dir.join("missing.json.bak").exists());

        // An unreadable file is kept before the next device let in replaces it.
        std::fs::write(&path, r#"{"clients": [{"id": "a"}]}"#).unwrap();
        assert!(load(&path).is_empty());
        save(&path, clients.clone()).unwrap();
        let backup = std::fs::read_to_string(dir.join("remote-clients.json.bak")).unwrap();
        assert_eq!(backup, r#"{"clients": [{"id": "a"}]}"#);
        assert_eq!(load(&path), clients);

        // A device that cannot be read costs none of the others.
        let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        json["clients"][0]["role"] = "king".into();
        std::fs::write(&path, json.to_string()).unwrap();
        assert_eq!(load(&path), clients[1..]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
