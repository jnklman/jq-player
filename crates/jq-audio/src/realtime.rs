//! Keeps the audio callback on time when the system saves power.
//!
//! On a Windows notebook on battery, cpal's raised thread priority is not
//! enough: the scheduler parks cores and lowers clocks for a process that is
//! mostly idle, and WASAPI callbacks then come late (crackles, short drops).
//! The callback thread joins the multimedia class scheduler (MMCSS, task
//! "Pro Audio"), and the process opts out of power throttling (EcoQoS).
//! Elsewhere both are no-ops.

use std::sync::Once;

/// Process: asks the system not to throttle this process to save power.
/// Idempotent; called whenever an output opens.
pub(crate) fn keep_full_speed() {
    static DONE: Once = Once::new();
    DONE.call_once(imp::keep_full_speed);
}

/// The calling thread joins MMCSS as a pro audio thread for as long as it
/// lives. Call once, from a stream's callback thread.
pub(crate) fn join_pro_audio() {
    imp::join_pro_audio();
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{
        AVRT_PRIORITY_HIGH, AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
        AvSetMmThreadPriority, GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
        SetProcessInformation,
    };
    use windows_sys::w;

    pub(super) fn keep_full_speed() {
        // Control the execution speed and set it to "not throttled".
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        // Best effort: older Windows versions do not know the class.
        // SAFETY: `state` is a valid PROCESS_POWER_THROTTLING_STATE of the
        // given size; the pseudo handle of the current process needs no close.
        unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
    }

    /// A thread's registration. It would end with the thread, but its handle
    /// stays open in the process unless it is reverted.
    struct Registration(HANDLE);

    impl Drop for Registration {
        fn drop(&mut self) {
            // SAFETY: from a successful `AvSetMmThreadCharacteristicsW` on
            // this thread, whose `REGISTRATION` this is.
            unsafe { AvRevertMmThreadCharacteristics(self.0) };
        }
    }

    thread_local! {
        /// Dropped as the thread ends (when the stream is torn down).
        static REGISTRATION: RefCell<Option<Registration>> = const { RefCell::new(None) };
    }

    pub(super) fn join_pro_audio() {
        let mut task_index = 0u32;
        // SAFETY: a static, NUL-terminated wide string and a valid out
        // pointer.
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) };
        if handle.is_null() {
            return;
        }
        // SAFETY: the handle was just made.
        unsafe { AvSetMmThreadPriority(handle, AVRT_PRIORITY_HIGH) };
        let _ = REGISTRATION.try_with(|own| own.replace(Some(Registration(handle))));
    }

    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::System::Threading::GetProcessHandleCount;

        use super::*;

        #[test]
        fn threads_leave_no_handle_behind() {
            let handles = || {
                let mut count = 0;
                // SAFETY: the pseudo handle of this process and a valid out
                // pointer.
                unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
                count
            };
            let join = || std::thread::spawn(super::super::join_pro_audio).join().unwrap();
            join();
            let before = handles();
            (0..500).for_each(|_| join());
            // (Other tests open some of their own meanwhile.)
            assert!(handles() < before + 250, "{before} handles before, {} now", handles());
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn keep_full_speed() {}
    pub(super) fn join_pro_audio() {}
}
