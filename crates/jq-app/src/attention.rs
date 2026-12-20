//! The window's taskbar button blinks while the program needs the operator and no window of it has the keyboard focus
//! ([`crate::no_focus::AppFocus`]):
//!
//! - the keys don't reach the program and the setting warns of it ([`no_focus::warns`]): only a few times
//!   ([`Blink::Briefly`]), as the operator may well be working in another program,
//! - a question is open in the window (leaving the show, an autosave found, files whose names are taken, …); a dialog
//!   the operator opened to edit something waits for nobody,
//! - an error, or a device asking to be let in, was reported since the program last had the focus
//!   ([`crate::notices::Shelf::calls_since`]), until it is dismissed.
//!
//! For the last two it blinks on ([`Blink::Steadily`]). The first and the last concern the main window's button, a
//! question that of the window it is asked in. It stops as soon as the program has the focus or the reason is gone. A
//! system dialog of the program's own (a file picker) takes the focus from its windows but not the operator from the
//! program, so nothing blinks then (known on Windows only).
//!
//! It follows the state, not the drawing: a minimized window is not drawn. On Windows the button blinks as often as
//! told or until told to stop, which GPUI's `request_attention` (one flash) does not offer. Elsewhere that has to
//! do: under X11 the window is marked urgent, which only its own focus takes back; Wayland and macOS do nothing.

use gpui_kit::{Context, Entity, Subscription, Window};

use crate::no_focus::{self, AppFocus};
use crate::store::Store;
use crate::widgets::DialogHost;

/// How a taskbar button blinks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blink {
    Off,
    /// A few times, for some seconds; the system then leaves the button highlighted.
    Briefly,
    /// Until it is no longer needed.
    Steadily,
}

/// The blinking of one window's taskbar button.
pub struct Attention {
    store: Entity<Store>,
    dialogs: Entity<DialogHost>,
    /// The main window, whose button also stands for what concerns the whole program.
    main: bool,
    /// The newest notice when the program last had the focus.
    seen: u64,
    blink: Blink,
    _subscriptions: Vec<Subscription>,
}

impl Attention {
    /// For `window` with its `dialogs`; `main`: it is the main window.
    pub fn new(
        store: Entity<Store>,
        dialogs: Entity<DialogHost>,
        main: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| this.update(window, cx)),
            cx.observe_in(&dialogs, window, |this, _, window, cx| this.update(window, cx)),
            cx.observe_global_in::<AppFocus>(window, Self::update),
        ];
        Self { store, dialogs, main, seen: 0, blink: Blink::Off, _subscriptions: subscriptions }
    }

    #[cfg(test)]
    pub fn blink(&self) -> Blink {
        self.blink
    }

    /// Starts or stops the blinking as things are now.
    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let blink = if no_focus::focused(cx) {
            self.seen = store.notices.last_id();
            Blink::Off
        } else {
            let called = self.main && store.notices.calls_since(self.seen);
            let wanted = if called || self.dialogs.read(cx).asks() {
                Blink::Steadily
            } else if self.main && no_focus::warns(store) {
                Blink::Briefly
            } else {
                Blink::Off
            };
            if wanted != Blink::Off && platform::own_window_in_front() { Blink::Off } else { wanted }
        };
        if blink != self.blink {
            self.blink = blink;
            platform::blink(window, blink, cx);
        }
    }
}

#[cfg(windows)]
mod platform {
    use gpui_kit::{App, Window};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_STOP, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow,
        GetWindowThreadProcessId,
    };

    use super::Blink;

    /// How often [`Blink::Briefly`] blinks, about once a second.
    const BRIEFLY: u32 = 5;

    /// Whether the window in front is the program's, also one GPUI does not know (a file picker).
    pub fn own_window_in_front() -> bool {
        let mut process = 0;
        // SAFETY: both only ask; a window gone meanwhile (or none) leaves `process` at 0, which is not ours.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
        process == std::process::id()
    }

    /// Makes the taskbar button blink so from now on; steadily ends by itself when the window comes to the front.
    /// Done on a later turn of the loop, as it may send the window messages, which GPUI must not get while it is busy
    /// with this one.
    pub fn blink(window: &Window, blink: Blink, cx: &App) {
        let Some(hwnd) = crate::panel_windows::hwnd(window) else {
            return;
        };
        let (flags, count) = match blink {
            Blink::Off => (FLASHW_STOP, 0),
            Blink::Briefly => (FLASHW_TRAY, BRIEFLY),
            Blink::Steadily => (FLASHW_TRAY | FLASHW_TIMERNOFG, u32::MAX),
        };
        cx.spawn(async move |_| {
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd,
                dwFlags: flags,
                uCount: count,
                // The speed of the text cursor's blinking.
                dwTimeout: 0,
            };
            // SAFETY: `info` is complete and lives through the call; a window closed meanwhile only makes it fail.
            unsafe { FlashWindowEx(&info) };
        })
        .detach();
    }
}

#[cfg(not(windows))]
mod platform {
    use gpui_kit::{App, Window};

    use super::Blink;

    pub fn own_window_in_front() -> bool {
        false
    }

    pub fn blink(window: &Window, blink: Blink, _: &App) {
        if blink != Blink::Off {
            window.request_attention();
        }
    }
}
