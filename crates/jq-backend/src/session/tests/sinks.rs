//! Audio outputs that only exist here: what a device by such a name would play goes to the test.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jq_audio::{AudioError, AudioOutput, OutputSpec};
use jq_engine::Controller;

/// Gets the interleaved samples of each callback, and how many channels they are for.
type Play = Arc<dyn Fn(&[f32], usize) + Send + Sync>;

#[derive(Clone)]
struct Sink {
    channels: u16,
    play: Play,
    /// How long it takes to open.
    takes: Duration,
}

/// By their names.
static SINKS: Mutex<BTreeMap<String, Sink>> = Mutex::new(BTreeMap::new());

/// From now on there is a device `name`, which nobody else may use.
pub(crate) fn plug_in(name: &str, channels: u16, play: impl Fn(&[f32], usize) + Send + Sync + 'static) {
    assert!(name.starts_with('@'), "no real one has such a name");
    SINKS.lock().unwrap().insert(name.into(), Sink { channels, play: Arc::new(play), takes: Duration::ZERO });
}

/// Its driver takes its time from now on, and says so.
pub(crate) fn slow_down(name: &str, takes: Duration) {
    SINKS.lock().unwrap().get_mut(name).unwrap().takes = takes;
}

/// Like a device that runs with two channels unless more are needed.
pub(crate) fn open(
    spec: &OutputSpec,
    max_voices: usize,
) -> Option<Result<(AudioOutput, Controller), AudioError>> {
    let Sink { channels: most, play, takes } = SINKS.lock().unwrap().get(spec.device.as_ref()?)?.clone();
    let _waits = jq_audio::this_thread_waits();
    std::thread::sleep(takes);
    let channels = spec.channels.unwrap_or(2).max(spec.min_channels).min(most);
    let sink = move |samples: &[f32]| play(samples, usize::from(channels));
    Some(Ok(AudioOutput::into_sink(48_000, channels, most, max_voices, sink)))
}
