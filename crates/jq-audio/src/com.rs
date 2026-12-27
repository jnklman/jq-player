//! COM for WASAPI: keeps cpal's device list live and tells when the system
//! default output or input device changes, or the devices there are.
//!
//! cpal keeps one `IMMDeviceEnumerator` for the process and creates it on
//! whichever thread asks first, in that thread's single-threaded apartment
//! (cpal issue #1302, open in 0.18.2). Here that is often a supervisor
//! thread, which ends when the audio settings change; the enumerator is then
//! used outside its apartment, which can misreport devices or crash the
//! process. Created first on a thread of the multithreaded apartment that
//! lives as long as the process, it stays valid.
//!
//! The same thread registers for device changes; the callback only counts them
//! (see [`default_changes`] and [`list_changes`]). That replaces cpal's callbacks for
//! its virtual default device (issue #1402, see `concrete_default` in
//! `devices.rs`) and goes once that is fixed; the enumerator part goes once
//! #1302 is. Elsewhere all of this is a no-op.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

/// Changes of the system default output device so far.
static DEFAULT_CHANGES: AtomicU64 = AtomicU64::new(0);
/// The same for the default input device.
static DEFAULT_INPUT_CHANGES: AtomicU64 = AtomicU64::new(0);
/// Changes of any kind that show in the lists of devices.
#[cfg(windows)]
static LIST_CHANGES: AtomicU64 = AtomicU64::new(0);

/// Call before the first use of cpal's devices; idempotent.
pub(crate) fn ready() {
    static DONE: Once = Once::new();
    DONE.call_once(imp::start);
}

/// How often the system default output device has changed; compare two
/// readings to see whether it did in between. Always 0 outside Windows.
pub(crate) fn default_changes() -> u64 {
    DEFAULT_CHANGES.load(Ordering::Relaxed)
}

/// Like [`default_changes`], for the default input device.
pub(crate) fn default_input_changes() -> u64 {
    DEFAULT_INPUT_CHANGES.load(Ordering::Relaxed)
}

/// How often a device came or went, was switched on or off, or became the
/// default one, since [`ready`]. One that is plugged in may count several times.
#[cfg(windows)]
pub(crate) fn list_changes() -> u64 {
    LIST_CHANGES.load(Ordering::Relaxed)
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;

    use cpal::traits::HostTrait;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
        IMMNotificationClient_Impl, MMDeviceEnumerator, eCapture, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::{PCWSTR, implement};

    use super::{DEFAULT_CHANGES, DEFAULT_INPUT_CHANGES, LIST_CHANGES};

    pub(super) fn start() {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("jq-com".into()).spawn(move || {
            // SAFETY: no reserved pointer; the thread never uninitializes, so
            // the apartment (and what lives in it) lasts as long as the process.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // Creates cpal's enumerator on this thread (cpal's own STA
            // initialization fails with RPC_E_CHANGED_MODE, which it accepts).
            let _ = cpal::default_host().devices();
            // Kept registered for the life of the process.
            let _watch = watch_devices();
            let _ = tx.send(());
            loop {
                std::thread::park();
            }
        });
        // Without the thread, cpal creates the enumerator itself.
        if spawned.is_ok() {
            let _ = rx.recv();
        }
    }

    /// Registers for device changes; `None` if Windows refuses, and then
    /// outputs on the default device do not follow it, nor do the lists.
    fn watch_devices() -> Option<(IMMDeviceEnumerator, IMMNotificationClient)> {
        // SAFETY: COM is initialized on this thread; the client is a COM
        // object of our own that stays alive with the registration.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let client: IMMNotificationClient = Changes.into();
            enumerator.RegisterEndpointNotificationCallback(&client).ok()?;
            Some((enumerator, client))
        }
    }

    /// Counts device changes. Runs on threads of the audio service's
    /// notifications: it must not block, and it makes no COM calls, so it
    /// leaves those threads as it finds them.
    #[implement(IMMNotificationClient)]
    struct Changes;

    fn list_changed() -> windows::core::Result<()> {
        LIST_CHANGES.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    impl IMMNotificationClient_Impl for Changes_Impl {
        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            _id: &PCWSTR,
        ) -> windows::core::Result<()> {
            if role == eConsole {
                match flow {
                    f if f == eRender => &DEFAULT_CHANGES,
                    f if f == eCapture => &DEFAULT_INPUT_CHANGES,
                    _ => return Ok(()),
                }
                .fetch_add(1, Ordering::Relaxed);
                return list_changed();
            }
            Ok(())
        }

        fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
            list_changed()
        }

        fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            list_changed()
        }

        fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            list_changed()
        }

        fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn start() {}
}
