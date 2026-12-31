//! The program without its window, for trying two of them side by side in processes of their own: it starts on a folder of
//! its own and does what lines of JSON on its standard input say, one answer a line on its standard output.
//!
//! `cargo run -p jq-backend --example computer -- <folder>`; then `["cmd", "go"]`, a line of the command panel, or one of
//! the words in `Computer::answer`. The settings are `<folder>/config/settings.json`: write `"device": "@silent"` into it
//! first, or the system's default output is opened.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jq_backend::backend::{self, EventSink, Reply, Request, RuntimeState, Services, ShowEvent};
use jq_backend::language::LanguageInfo;
use jq_backend::library::Libraries;
use jq_backend::recent::RecentShows;
use jq_backend::redundancy::{self, Answer, Call};
use jq_backend::remote::{self, Hub, Registry, Remote};
use jq_backend::session::{BoardOp, EditOp, Import, ShowView, SystemInputs, WorkingEvent};
use jq_backend::startup;
use jq_backend::writer::Writer;
use jq_core::keys::ControlAction;
use jq_core::{LevelMeter, LocalSettings, NewShowOptions, Notice, PeakCache};
use jq_show::Cell;
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(20);

/// Seconds since 1970, the same clock for all processes of the computer.
fn now() -> f64 {
    secs(SystemTime::now())
}

fn secs(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

/// What the show thread has told last, and what has changed about the two computers since asked, with when.
#[derive(Default)]
struct Told {
    state: RuntimeState,
    at: f64,
    view: Option<Box<ShowView>>,
    log: Vec<(f64, String)>,
}

struct Sink(Arc<Mutex<Told>>);

impl EventSink for Sink {
    fn show(&self, event: ShowEvent) {
        self.0.lock().unwrap().view = event.view;
    }
    fn state(&self, state: &RuntimeState) {
        let mut told = self.0.lock().unwrap();
        let line = |state: &RuntimeState| {
            let state = &state.redundancy;
            let trouble = state.trouble.map(|trouble| (trouble.failure, trouble.asks));
            let (link, lacks, question) = (&state.link, &state.lacks, state.question);
            let (tone, term) = (state.tone, state.term);
            format!("{:?} {link:?} {trouble:?} {question:?} {lacks:?} {tone:?} {term}", state.phase)
        };
        let news = line(state);
        if news != line(&told.state) {
            told.log.push((now(), news));
        }
        (told.state, told.at) = (state.clone(), now());
    }
    fn working(&self, _: WorkingEvent) {}
    fn meters(&self, _: Vec<LevelMeter>) {}
    fn notice(&self, notice: Notice) {
        self.0.lock().unwrap().log.push((now(), format!("notice {notice:?}")));
    }
    fn control(&self, _: ControlAction) {}
    fn osc_on_selected(&self, _: jq_core::osc::Message) {}
    fn language(&self, _: &LanguageInfo) {}
}

struct Computer {
    tx: Sender<Request>,
    told: Arc<Mutex<Told>>,
    registry: Registry,
    writer: Writer,
}

fn main() {
    let dir = PathBuf::from(std::env::args_os().nth(1).expect("a folder of its own"));
    let computer = start(&dir);
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let answer = match serde_json::from_str::<Vec<Value>>(&line) {
            Ok(words) => computer.answer(&words).unwrap_or_else(|e| json!({ "error": e })),
            Err(e) => json!({ "error": e.to_string() }),
        };
        if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() || line.starts_with("[\"quit\"") {
            return;
        }
    }
}

/// As `bridge::start` of the program does it.
fn start(dir: &Path) -> Computer {
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let settings_file = backend::settings_file(Some(&config));
    let (writer, writes) = Writer::spawn();
    let hub = Hub::default();
    let registry = Registry::kept_in(&config, &writer, |_: &remote::RemoteStatus| {}, Arc::new(|_| {}));
    let services = Services {
        settings_file: settings_file.clone(),
        peaks: Arc::new(PeakCache::new(dir.join("cache/peaks"))),
        writer: writer.clone(),
        libraries: Arc::new(Libraries::load(Some(config.join("libraries")), Some(writer.clone()), None)),
        recent: Arc::new(RecentShows::load(Some(&config), writer.clone())),
        hub: hub.clone(),
        inputs: Arc::new(SystemInputs),
        displays: Arc::new(|_| {}),
        redundancy: redundancy::Services {
            file: config.join("redundancy.json"),
            copies: dir.join("data/redundancy"),
            opener: Arc::new(redundancy::Tcp),
        },
    };
    let previews = Arc::new(remote::Previews::new(dir.join("cache/previews")));
    let told = Arc::<Mutex<Told>>::default();
    let devices = registry.clone();
    let tx = backend::spawn(Sink(told.clone()), services, writes, move |backend| {
        let shared = remote::Shared::new(backend, hub, devices, Arc::new(|_: &str| None), previews);
        Remote::new(shared, Arc::new(|_| {}))
    });
    let plan = startup::plan(&settings_file, &writer, &tx, None).unwrap();
    if let Some(path) = plan.open {
        let failed = |notice, path: PathBuf| eprintln!("{}: {notice:?}", path.display());
        startup::open(&tx, path, failed).unwrap();
    }
    Computer { tx, told, registry, writer }
}

type Answered = Result<Value, String>;

fn from<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| e.to_string())
}

fn text(value: &Value) -> Result<&str, String> {
    value.as_str().ok_or_else(|| "a text is missing".into())
}

impl Computer {
    fn ask<T: Send + 'static>(&self, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
        let (reply, answer) = std::sync::mpsc::channel();
        self.tx.send(request(reply)).map_err(|e| e.to_string())?;
        answer.recv_timeout(PATIENCE).map_err(|e| e.to_string())?.map_err(|e| format!("{e:?}"))
    }

    fn edit(&self, op: EditOp) -> Answered {
        self.ask(|reply| Request::Edit(Box::new(op), reply)).map(|_| Value::Null)
    }

    fn call(&self, call: Call) -> Answered {
        self.ask(|reply| Request::Redundancy(call, reply)).map(Value::from)
    }

    fn settings(&self) -> LocalSettings {
        self.told.lock().unwrap().view.as_ref().map(|view| view.settings.clone()).unwrap_or_default()
    }

    /// What `words` ask for: the first says what, the second with which value.
    fn answer(&self, words: &[Value]) -> Answered {
        let none = Value::Null;
        let value = words.get(1).unwrap_or(&none);
        match words.first().map(text).ok_or("what?")?? {
            "cmd" => {
                let command = match jq_core::command::parse(text(value)?) {
                    Some(Ok(command)) => Box::new(command),
                    other => return Err(format!("{other:?}")),
                };
                let done = self.ask(|reply| Request::Command(command, Vec::new(), reply))?;
                done.map(|_| Value::Null).map_err(|e| format!("{e:?}"))
            }
            "act" => {
                self.tx.send(Request::Action(from(value)?)).map_err(|e| e.to_string())?;
                Ok(now().into())
            }
            "new" => {
                let dir = Some(PathBuf::from(text(value)?));
                let name = words.get(2).map_or(Ok("Show"), text)?.to_owned();
                let options = Box::new(NewShowOptions { dir, ..NewShowOptions::default() });
                self.ask(|reply| Request::New { name, options, reply }).map(Value::from)
            }
            "open" => self
                .ask(|reply| Request::Open(text(value).unwrap_or_default().into(), reply))
                .map(Value::from),
            "close" => self.ask(Request::CloseShow).map(Value::from),
            "save" => self.ask(Request::Save).map(Value::from),
            "recover" => self.ask(|reply| Request::Recover(value == true, reply)).map(Value::from),
            "show-mode" => self.ask(|reply| Request::SetShowMode(value == true, reply)).map(Value::from),
            "sounds" => {
                let copy = words.get(2) != Some(&Value::Bool(false));
                let import = Import { copy_outside: copy, ..Import::default() };
                self.edit(EditOp::AddSounds { paths: from(value)?, index: None, import, group: None })
            }
            "playlist" => {
                let (paths, import) = (from(value)?, Import { copy_outside: true, ..Import::default() });
                self.edit(EditOp::AddPlaylist { paths, index: None, import, group: None })
            }
            "insert" => {
                let kind = text(value)?;
                let (index, group) = (None, None);
                self.edit(match kind {
                    "osc" => EditOp::AddOsc { index, group },
                    "wait" => EditOp::AddWait { index, group },
                    _ => EditOp::AddControl { kind: from(value)?, index, targets: None, group },
                })
            }
            "board" => {
                let import = Import { copy_outside: true, ..Import::default() };
                let op =
                    Box::new(EditOp::AddSounds { paths: from(value)?, index: None, import, group: None });
                self.edit(EditOp::Board(BoardOp::Fill { page: None, cell: Cell { column: 0, row: 0 }, op }))
            }
            "cue" => self.edit(EditOp::UpdateCue { cue: from(value)? }),
            "devices" => self.edit(EditOp::SetDevices { devices: from(value)? }),
            "undo" => self.edit(EditOp::Undo),
            // Some of the settings, the others staying as they are.
            "settings" => {
                let mut all = serde_json::to_value(self.settings()).map_err(|e| e.to_string())?;
                for (key, value) in value.as_object().ok_or("an object")? {
                    all[key] = value.clone();
                }
                let settings = from(&all)?;
                self.ask(|reply| Request::SetSettings(settings, reply)).map(Value::from)
            }
            "set" => {
                let mut all = json!(self.told.lock().unwrap().state.redundancy.settings);
                for (key, value) in value.as_object().ok_or("an object")? {
                    all[key] = value.clone();
                }
                self.call(Call::Set(from(&all)?))
            }
            "rename" => self.call(Call::Rename(from(value)?)),
            "code" => self.call(Call::ShowCode(value != false)),
            "pair" => self.call(Call::Pair(text(value)?.into())),
            "unpair" => self.call(Call::Unpair),
            "search" => self.call(Call::Search(value != false)),
            "answer" => self.call(Call::Answer(match text(value)? {
                "mine" => Answer::Mine,
                "theirs" => Answer::Theirs,
                _ => Answer::Follow,
            })),
            "try-folder" => self.call(Call::TryFolder(text(value)?.into())),
            "accept-folder" => self.call(Call::AcceptFolder),
            "copy-all" => self.call(Call::CopyAll(text(value)?.into())),
            "send-unsent" => self.call(Call::SendUnsent(value.as_u64())),
            "dismiss-unsent" => self.call(Call::DismissUnsent(value.as_u64())),
            "take-over" => self.call(Call::TakeOver { by_control: value == true }),
            "keep-waiting" => self.call(Call::KeepWaiting),
            "allow" => {
                let role = from(words.get(2).unwrap_or(&none))?;
                for client in
                    self.registry.status().clients.iter().filter(|client| client.name == text(value).unwrap())
                {
                    self.registry.set_role(&client.id, role).map_err(|e| format!("{e:?}"))?;
                }
                Ok(Value::Null)
            }
            "remote" => Ok(format!("{:?}", self.registry.status()).into()),
            "show" => Ok(json!(self.told.lock().unwrap().view.as_ref().map(|view| &view.show))),
            "view" => Ok(self.view()),
            "state" => Ok(self.state()),
            "log" => Ok(json!(std::mem::take(&mut self.told.lock().unwrap().log))),
            "quit" => {
                self.ask(Request::FinishLink)?;
                self.writer.flush(PATIENCE);
                Ok(Value::Null)
            }
            other => Err(format!("what is {other}?")),
        }
    }

    fn view(&self) -> Value {
        let told = self.told.lock().unwrap();
        let Some(view) = &told.view else { return Value::Null };
        let bad = |info: &&jq_backend::session::CueInfo| info.missing || !info.problems.is_empty();
        json!({
            "name": view.name, "dirty": view.dirty, "recovery": view.recovery, "media_dir": view.media_dir,
            "path": view.path, "audio": format!("{:?}", view.audio),
            "missing": view.cue_info.values().filter(bad).count(),
        })
    }

    fn state(&self) -> Value {
        let told = self.told.lock().unwrap();
        let state = &told.state.redundancy;
        let debug = |value: &dyn std::fmt::Debug| format!("{value:?}");
        let unsent =
            state.unsent.iter().map(|unsent| json!([unsent.id, unsent.name.number, debug(&unsent.problem)]));
        let time = |at: Option<SystemTime>| at.map(secs);
        json!({
            "at": told.at, "now": now(), "armed": told.state.playhead_armed, "run": told.state.run,
            "phase": debug(&state.phase), "link": debug(&state.link), "paired": state.paired,
            "peer": debug(&state.peer), "lacks": debug(&state.lacks), "question": debug(&state.question),
            "trouble": state.trouble.map(|trouble| debug(&trouble.failure)),
            "asks": state.trouble.is_some_and(|trouble| trouble.asks),
            "tone": debug(&state.tone), "pilot": debug(&state.pilot), "taken": debug(&state.taken),
            "together": debug(&state.together), "apart": state.together.as_ref().and_then(|with| with.apart_ms),
            "repairs": state.together.as_ref().map(|with| with.repairs), "limits": debug(&state.limits),
            "media": debug(&state.media), "unsent": unsent.collect::<Vec<_>>(), "held": state.held,
            "last_go": time(state.last_go.map(|go| go.at)), "last": debug(&state.last_command),
            "unsaved_there": state.unsaved_there, "term": state.term, "refused": state.refused,
            "code": state.pairing_code, "pairing_error": debug(&state.pairing_error),
            "found": debug(&state.found), "addresses": state.addresses,
        })
    }
}
