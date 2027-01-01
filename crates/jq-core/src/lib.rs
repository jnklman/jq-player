//! Show controller of jQ Player: runs a show's cue list on the audio engine.

mod busses;
pub mod command;
mod ducks;
mod effects;
pub mod error;
mod faders;
mod forward;
mod inputs;
pub mod keys;
mod loader;
mod meters;
pub mod midi;
mod mirror;
mod notice;
mod order;
pub mod osc;
mod parts;
pub mod peaks;
mod preload;
mod runner;
mod settings;
mod space;
mod trim;
mod watch;

pub use effects::most_reverbs;
pub use inputs::{InputEngine, InputProblem, InputRoute, InputStatus};
pub use jq_media::EXTENSIONS as AUDIO_EXTENSIONS;
pub use loader::{FileLoader, Hold, MediaLoader};
pub use meters::{LevelMeter, MeterOf, Meters};
pub use mirror::{Commanded, Compared, Missed, Offset, Repair, Repaired, Snapshot as RunnerSnapshot, Told};
pub use notice::{CueName, DeviceRole, FadingIgnores, Level, LoadRefusal, Notice, PortKind};
pub use peaks::{PeakCache, Prewarmer};
pub use preload::PreloadState;
pub use runner::{
    Action, ActiveState, BusState, Control, EffectState, EffectTap, EffectTo, EffectValueState, FadeOut,
    FadingState, FollowState, GapState, HeldMessage, ItemState, LiveState, LoopGapState, NoPreview,
    OutgoingMessage, PassState, PreviewSound, PreviewState, RepeatState, Runner, State, StopwatchState,
    TailState, TimecodeState, WaitingState, press_of,
};
pub use settings::{
    BusSide, EscapeMode, InputPatch, InputPatches, InputSource, KEEP_ALIVE_RANGE, LocalSettings, LtcOut,
    NewShowOptions, OpenLast, OutputLevel, OutputLevels, OutputMatrix, PRELOAD_RANGE, PilotTone,
    RedundancyRole, RedundancySettings, RemoteSettings, Route, Routing, SaveAsOptions, SelectionMode,
    SharedSettings, Startup, TakeoverMode, ToneInput, WatchMode, WheelMode,
};
pub use space::free_space;
pub use watch::{MediaWatcher, Snapshot, Stamps};

#[cfg(test)]
mod tests;
