//! At which addresses this computer is found, looked up on a thread: the system may take its time to tell.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(2);

/// The thread ends with this.
pub struct Addresses {
    now: Arc<Mutex<Vec<String>>>,
    _ends: Sender<()>,
}

impl Addresses {
    pub fn follow() -> Self {
        Self::over(own_addresses)
    }

    fn over(look: impl Fn() -> Vec<String> + Send + 'static) -> Self {
        let now = Arc::<Mutex<Vec<String>>>::default();
        let (ends, ended) = mpsc::channel();
        let list = now.clone();
        // (Without a thread none are shown.)
        let _ = std::thread::Builder::new().name("jq-addresses".into()).spawn(move || {
            loop {
                let found = look();
                *list.lock().unwrap_or_else(PoisonError::into_inner) = found;
                if ended.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { now, _ends: ends }
    }

    pub fn now(&self) -> Vec<String> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The IPv4 addresses that others reach.
fn own_addresses() -> Vec<String> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let reachable = interfaces
        .iter()
        .filter(|i| i.ip().is_ipv4() && !i.is_loopback() && !i.is_link_local() && i.is_oper_up());
    let mut addresses: Vec<String> = reachable.map(|interface| interface.ip().to_string()).collect();
    addresses.dedup();
    addresses
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_system_that_does_not_answer_holds_nobody_up() {
        let (answer, answered) = mpsc::channel::<()>();
        let start = Instant::now();
        let addresses = Addresses::over(move || {
            let _ = answered.recv();
            vec!["192.168.10.2".into()]
        });
        assert!(addresses.now().is_empty() && start.elapsed() < Duration::from_secs(1));
        answer.send(()).unwrap();
        while addresses.now().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
