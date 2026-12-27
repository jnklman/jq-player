//! Writes shows out as their file would have them, and hashes them, on a thread of its own: for a large one that takes
//! longer than a GO may wait.

use std::sync::mpsc::{self, Receiver, Sender};

use jq_show::Show;

use super::versions;

/// Which version of which open show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// [`crate::session::Session::serial`]
    pub serial: u64,
    /// The editor's revision.
    pub revision: u64,
}

pub struct Packed {
    pub mark: Mark,
    pub json: String,
    pub hash: String,
}

impl Packed {
    fn new(mark: Mark, show: &Show) -> Self {
        let json = String::from_utf8(show.file_json()).unwrap_or_default();
        Self { mark, hash: versions::hash(json.as_bytes()), json }
    }
}

pub struct Packer {
    jobs: Sender<(Mark, Show)>,
    done: Receiver<Packed>,
    finished: Sender<Packed>,
    busy: bool,
}

impl Packer {
    /// `wake` is called once a show is packed.
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, queue) = mpsc::channel::<(Mark, Show)>();
        let (finished, done) = mpsc::channel();
        let results = finished.clone();
        let spawned = std::thread::Builder::new().name("jq-pack".into()).spawn(move || {
            for (mark, show) in queue {
                if results.send(Packed::new(mark, &show)).is_err() {
                    return;
                }
                wake();
            }
        });
        if let Err(e) = spawned {
            eprintln!("packing thread not started, packing in place: {e}");
        }
        Self { jobs, done, finished, busy: false }
    }

    /// Whether one is still being packed; the next has to wait for it.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn pack(&mut self, mark: Mark, show: Show) {
        self.busy = true;
        if let Err(mpsc::SendError((mark, show))) = self.jobs.send((mark, show)) {
            let _ = self.finished.send(Packed::new(mark, &show));
        }
    }

    pub fn take(&mut self) -> Option<Packed> {
        let packed = self.done.try_recv().ok()?;
        self.busy = false;
        Some(packed)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// What an edit of a large show costs the show thread, and how long it takes to be on its way: run with
    /// `--ignored --nocapture`, also with `--release`.
    #[test]
    #[ignore = "a measurement"]
    fn cost_of_a_large_show() {
        let sound = |i: usize| {
            let kind =
                jq_show::CueKind::Sound(jq_show::SoundCue::new(format!("act 1/scene {i}/sound {i}.wav")));
            let mut cue = jq_show::Cue::new(kind);
            cue.number = i.to_string();
            cue.title = format!("Sound {i}");
            cue
        };
        let show = Show { cues: (0..1000).map(sound).collect(), ..Show::default() };
        let best = |work: &mut dyn FnMut()| {
            let times = (0..50).map(|_| {
                let start = Instant::now();
                work();
                start.elapsed()
            });
            times.min().unwrap()
        };
        let mark = Mark { serial: 0, revision: 0 };
        let json = Packed::new(mark, &show).json;
        println!("1000 cues, {} kB", json.len() / 1000);
        println!("copy (show thread): {:?}", best(&mut || drop(std::hint::black_box(show.clone()))));
        println!(
            "pack (own thread): {:?}",
            best(&mut || drop(std::hint::black_box(Packed::new(mark, &show))))
        );
        let path = std::path::Path::new("a.jqshow");
        println!("read (backup): {:?}", best(&mut || drop(Show::from_file_json(path, &json).unwrap())));
        println!("compare: {:?}", best(&mut || assert!(show == show.clone())));
    }
}
