//! Audio devices. An [`AudioOutput`] opens a cpal stream and runs the engine's mixer in it; a [`Capture`] takes in what
//! an input delivers, for the engine's live inputs.

use std::sync::{Mutex, MutexGuard, PoisonError};

mod asio;
mod capture;
mod com;
mod devices;
mod error;
mod lists;
mod output;
mod pilot;
#[cfg(target_os = "linux")]
mod pipewire_default;
mod realtime;
mod watch;

pub use capture::{
    Capture, CaptureInfo, CaptureSource, CaptureSpec, CaptureState, CaptureStatus, Channels, DirectSound,
    InputDevice, InputDeviceInfo, ProgramInfo, ProgramOutput, RouteId, is_same_program, list_input_devices,
    list_programs, release_programs,
};
pub use devices::{
    DEFAULT_DEVICE, DefaultConfig, DeviceInfo, SILENT_DEVICE, default_host_name, end_despite_stuck_threads,
    host_names, list_devices,
};
pub use error::AudioError;
pub use lists::ListWatch;
pub use output::patience::{Waiting, Waits, this_thread_waits};
pub use output::{AudioOutput, DeviceProbe, HANGS, HANGS_WAITING, OutputInfo, OutputSpec, ToneOut};
pub use pilot::{BACKUP_TONE, Detector, Ear, Heard, PRIMARY_TONE, Sense};

/// The contents of `mutex`, also after a thread has panicked with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
