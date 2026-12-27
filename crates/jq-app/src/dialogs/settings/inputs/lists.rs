//! The input devices the inputs tab offers, by audio host, and the programs: each host's are asked for once and again on
//! request ([`Request::ListInputs`], [`Request::ListPrograms`]), which may take seconds; meanwhile what is patched goes
//! by its last known name. Where the system tells of changes they are asked for again by themselves ([`refresh`]), which
//! nothing shows but the new list.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gpui_kit::{Context, Task};
use jq_audio::{InputDeviceInfo, ListWatch, ProgramInfo};
use jq_backend::backend::Request;
use jq_backend::session::InputDevices;

use super::super::search::SettingsTab;
use super::SettingsDialog;
use crate::audio_setup::Seen;

/// The devices as far as they are known. A host is named as the audio layer names it; `None` is the system's default
/// one, whatever that is.
#[derive(Default)]
pub struct InputLists {
    pub hosts: Vec<String>,
    /// The name of the system's default host.
    default: Option<String>,
    devices: BTreeMap<String, Vec<InputDeviceInfo>>,
    /// The hosts asked for, with how often: only the latest answer is kept, and `true` while it is awaited.
    asked: HashMap<Option<String>, (u64, bool)>,
    programs: Vec<ProgramInfo>,
    /// As `asked`, for the programs.
    programs_asked: (u64, bool),
    devices_seen: Seen,
    programs_seen: Seen,
}

impl InputLists {
    /// The host's name, also of the default one once it is known.
    pub fn name_of<'a>(&'a self, host: Option<&'a str>) -> Option<&'a str> {
        host.or(self.default.as_deref())
    }

    /// The input devices of `host`; `None` while they are not known.
    pub fn devices(&self, host: Option<&str>) -> Option<&[InputDeviceInfo]> {
        self.devices.get(self.name_of(host)?).map(Vec::as_slice)
    }

    /// The programs that can be captured; none where the system cannot do that.
    pub fn programs(&self) -> &[ProgramInfo] {
        &self.programs
    }

    /// Whether the programs were never asked for.
    pub(super) fn lacks_programs(&self) -> bool {
        self.programs_asked.0 == 0
    }

    pub fn is_loading_programs(&self) -> bool {
        self.programs_asked.1
    }

    /// Whether the devices of `host` are being looked for.
    pub fn is_loading(&self, host: Option<&str>) -> bool {
        let awaited = |host: &Option<String>| self.asked.get(host).is_some_and(|(_, awaited)| *awaited);
        let is_default = self.default.is_none() || self.name_of(host) == self.default.as_deref();
        awaited(&host.map(str::to_owned))
            || awaited(&self.name_of(host).map(str::to_owned))
            || is_default && awaited(&None)
    }

    /// The host to ask for next, if any: first the default one, which also tells the hosts there are, then those of
    /// `used`.
    pub(super) fn missing<'a>(
        &self,
        used: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Option<Option<String>> {
        match self.asked.get(&None) {
            None => return Some(None),
            Some((_, true)) => return None,
            Some(_) => {}
        }
        used.into_iter()
            .flatten()
            .find(|host| {
                Some(*host) != self.default.as_deref() && !self.asked.contains_key(&Some((*host).into()))
            })
            .map(|host| Some(host.to_owned()))
    }

    fn ask(&mut self, host: &Option<String>) -> u64 {
        let asked = self.asked.entry(host.clone()).or_default();
        *asked = (asked.0 + 1, true);
        asked.0
    }

    /// The hosts to ask again as their devices have changed, by `count` (of a host, `None` if it does not tell).
    fn outdated(&mut self, count: impl Fn(&str) -> Option<u64>) -> Vec<Option<String>> {
        let (mut names, mut hosts, mut changes) = (BTreeSet::new(), Vec::new(), None);
        for host in self.asked.keys() {
            // (The default one may have been asked for by its name as well.)
            if let Some(name) = self.name_of(host.as_deref())
                && let Some(count) = count(name)
                && names.insert(name)
            {
                changes = Some(count);
                hosts.push(host.clone());
            }
        }
        let free = !self.asked.values().any(|(_, awaited)| *awaited);
        match changes {
            Some(count) if self.devices_seen.is_due(count, free) => hosts,
            _ => Vec::new(),
        }
    }

    /// Takes the answer to the asking number `turn` (`None`: there is none); false if a later one is awaited.
    fn answered(&mut self, host: &Option<String>, turn: u64, found: Option<InputDevices>) -> bool {
        match self.asked.get_mut(host) {
            Some(asked) if asked.0 == turn => asked.1 = false,
            _ => return false,
        }
        match found {
            Some(InputDevices { hosts, host: name, devices }) => {
                if host.is_none() {
                    self.default = Some(name.clone());
                }
                self.hosts = hosts;
                self.devices.insert(name, devices);
            }
            None => {
                if let Some(name) = self.name_of(host.as_deref()).map(str::to_owned) {
                    self.devices.remove(&name);
                }
            }
        }
        true
    }
}

/// Looks for the input devices of `host`; a failure is an error notice.
pub fn load(this: &mut SettingsDialog, host: Option<String>, cx: &mut Context<SettingsDialog>) {
    let turn = this.fields.inputs.lists.ask(&host);
    let asked = host.clone();
    let answer = this.store.read(cx).request(|reply| Request::ListInputs(asked, reply), cx);
    cx.spawn(async move |this, cx| {
        let answer = answer.await;
        let _ = this.update(cx, |this, cx| {
            let (found, error) = match answer {
                Some(Ok(found)) => (Some(found), None),
                Some(Err(e)) => (None, Some(e)),
                None => (None, None),
            };
            if this.fields.inputs.lists.answered(&host, turn, found)
                && let Some(e) = error
            {
                this.store.update(cx, |store, cx| store.fail(e, cx));
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// Looks for the programs; a failure is an error notice.
pub fn load_programs(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    let asked = &mut this.fields.inputs.lists.programs_asked;
    *asked = (asked.0 + 1, true);
    let turn = asked.0;
    let answer = this.store.read(cx).request(Request::ListPrograms, cx);
    cx.spawn(async move |this, cx| {
        let answer = answer.await;
        let _ = this.update(cx, |this, cx| {
            let lists = &mut this.fields.inputs.lists;
            if lists.programs_asked.0 != turn {
                return;
            }
            lists.programs_asked.1 = false;
            lists.programs = Vec::new();
            match answer {
                Some(Ok(found)) => lists.programs = found.unwrap_or_default(),
                Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                None => {}
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// Asks again for what has changed: the devices of each host that was asked for, and the programs while the tab shows
/// them. A failure leaves the list there is.
pub fn refresh(
    this: &mut SettingsDialog,
    watch: &ListWatch,
    cx: &mut Context<SettingsDialog>,
) -> Vec<Task<()>> {
    let shown = this.tab == SettingsTab::Inputs;
    let lists = &mut this.fields.inputs.lists;
    let hosts = lists.outdated(|host| watch.devices(host));
    let free = shown && !lists.lacks_programs() && !lists.is_loading_programs();
    let programs = lists.programs_seen.is_due(watch.programs(), free);
    let mut asked: Vec<_> = hosts.into_iter().map(|host| refresh_devices(this, host, cx)).collect();
    if programs {
        asked.push(refresh_programs(this, cx));
    }
    asked
}

pub(super) fn refresh_devices(
    this: &mut SettingsDialog,
    host: Option<String>,
    cx: &mut Context<SettingsDialog>,
) -> Task<()> {
    let asked = this.fields.inputs.lists.asked.entry(host.clone()).or_default();
    asked.0 += 1;
    let turn = asked.0;
    let of = host.clone();
    let answer = this.store.read(cx).request(|reply| Request::ListInputs(of, reply), cx);
    cx.spawn(async move |this, cx| {
        let Some(Ok(found)) = answer.await else { return };
        let _ = this.update(cx, |this, cx| {
            if this.fields.inputs.lists.answered(&host, turn, Some(found)) {
                cx.notify();
            }
        });
    })
}

pub(super) fn refresh_programs(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) -> Task<()> {
    let asked = &mut this.fields.inputs.lists.programs_asked;
    asked.0 += 1;
    let turn = asked.0;
    let answer = this.store.read(cx).request(Request::ListPrograms, cx);
    cx.spawn(async move |this, cx| {
        let Some(Ok(found)) = answer.await else { return };
        let found = found.unwrap_or_default();
        let _ = this.update(cx, |this, cx| {
            let lists = &mut this.fields.inputs.lists;
            // (Drawn again only for something new, as this comes every few seconds.)
            if lists.programs_asked.0 == turn && lists.programs != found {
                lists.programs = found;
                cx.notify();
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(host: &str, devices: usize) -> Option<InputDevices> {
        let device = |i: usize| InputDeviceInfo {
            id: format!("{host}:{i}"),
            name: format!("Device {i}"),
            description: String::new(),
            channels: Some(2),
            sample_rate: None,
            is_default: false,
        };
        Some(InputDevices {
            hosts: vec!["WASAPI".into(), "ASIO".into()],
            host: host.into(),
            devices: (0..devices).map(device).collect(),
        })
    }

    /// The default host is asked for first, another one only once its name is known, each once.
    #[test]
    fn each_host_is_asked_for_once() {
        let mut lists = InputLists::default();
        let used = [None, Some("WASAPI"), Some("ASIO")];
        assert_eq!(lists.missing(used), Some(None));
        let turn = lists.ask(&None);
        assert_eq!(lists.missing(used), None, "its name is not known yet");
        assert!(lists.is_loading(None) && lists.is_loading(Some("WASAPI")));
        assert!(lists.answered(&None, turn, found("WASAPI", 2)));
        assert_eq!(lists.devices(None), lists.devices(Some("WASAPI")));
        assert!(!lists.is_loading(None) && !lists.is_loading(Some("WASAPI")));
        assert_eq!(lists.missing(used), Some(Some("ASIO".into())));
        let turn = lists.ask(&Some("ASIO".into()));
        assert!(lists.is_loading(Some("ASIO")) && !lists.is_loading(None));
        assert!(lists.answered(&Some("ASIO".into()), turn, None));
        assert_eq!((lists.devices(Some("ASIO")), lists.missing(used)), (None, None), "not again by itself");
    }

    /// Changes are read once they are over, each host once, and not while an answer is awaited.
    #[test]
    fn changed_devices_are_asked_for_again() {
        let mut lists = InputLists::default();
        let changed =
            |lists: &mut InputLists, count| lists.outdated(|host| (host == "WASAPI").then_some(count));
        assert!(changed(&mut lists, 0).is_empty());
        let turn = lists.ask(&None);
        lists.answered(&None, turn, found("WASAPI", 1));
        for host in ["WASAPI", "ASIO"] {
            let host = Some(host.to_owned());
            let turn = lists.ask(&host);
            assert!(changed(&mut lists, 0).is_empty());
            lists.answered(&host, turn, None);
        }
        assert!(changed(&mut lists, 1).is_empty(), "more may come");
        assert!(changed(&mut lists, 3).is_empty());
        let asked = changed(&mut lists, 3);
        assert_eq!(asked.len(), 1);
        assert_ne!(asked[0].as_deref(), Some("ASIO"));
        assert!(changed(&mut lists, 3).is_empty(), "once");
        assert!(changed(&mut lists, 4).is_empty());
        let turn = lists.ask(&None);
        assert!(changed(&mut lists, 4).is_empty(), "an answer is awaited");
        lists.answered(&None, turn, found("WASAPI", 2));
        assert_eq!(changed(&mut lists, 4).len(), 1);
    }

    #[test]
    fn only_the_latest_answer_counts() {
        let mut lists = InputLists::default();
        let (first, second) = (lists.ask(&None), lists.ask(&None));
        assert!(!lists.answered(&None, first, found("WASAPI", 1)));
        assert!(lists.is_loading(None));
        assert!(lists.answered(&None, second, found("WASAPI", 3)));
        assert_eq!(lists.devices(None).map(<[_]>::len), Some(3));
    }
}
