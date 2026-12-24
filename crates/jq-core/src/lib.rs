//! Show controller of jQ Player: runs a show's cue list on the audio engine.

mod busses;
pub mod command;
mod ducks;
pub mod error;
mod faders;
mod forward;
mod inputs;
mod keepalive;
pub mod keys;
mod loader;
mod media_lock;
mod meters;
pub mod midi;
mod notice;
mod order;
pub mod osc;
mod parts;
pub mod peaks;
mod preload;
mod runner;
mod settings;
mod trim;
mod watch;

pub use inputs::{InputEngine, InputProblem, InputRoute, InputStatus};
pub use keepalive::{KeepAlive, KeepAliveState};
pub use loader::{BufferCache, FileLoader, Hold, MediaLoader};
pub use media_lock::MediaLock;
pub use meters::{LevelMeter, MeterOf, Meters};
pub use notice::{CueName, DeviceRole, FadingIgnores, Level, LoadRefusal, Notice};
pub use peaks::{PeakCache, Prewarmer};
pub use preload::PreloadState;
pub use runner::{
    Action, ActiveState, BusState, Control, FadeOut, FadingState, FollowState, GapState, ItemState,
    LiveState, LoopGapState, NoPreview, PassState, PreviewSound, PreviewState, RepeatState, Runner, State,
    StopwatchState, WaitingState, press_of,
};
pub use settings::{
    BusSide, DEFAULT_REMOTE_PORT, EscapeMode, InputPatch, InputPatches, InputSource, KEEP_ALIVE_RANGE,
    LocalSettings, NewShowOptions, OpenLast, OutputLevel, OutputLevels, OutputMatrix, PRELOAD_RANGE,
    RemoteSettings, Route, Routing, SaveAsOptions, SelectionMode, Startup, WatchMode, WheelMode,
};
pub use watch::{MediaWatcher, Snapshot, Stamps};

#[cfg(test)]
mod tests;
