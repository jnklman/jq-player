//! The input devices the inputs tab offers, by audio host: each host's are asked for once and again on request
//! ([`Request::ListInputs`]), which may take seconds; meanwhile what is patched goes by its last known name.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::Context;
use jq_audio::InputDeviceInfo;
use jq_backend::backend::Request;
use jq_backend::session::InputDevices;

use super::SettingsDialog;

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
