//! jq-player patch: fingers that come down on a touchpad, to stop a scroll that glides on.
//!
//! Direct Manipulation only gets to know of fingers that scroll (`DM_POINTERHITTEST`), so one that is just laid down or
//! taps did not stop the gliding. The touchpad's own reports (raw input of a precision touchpad) tell of every finger.
//! They are asked for only while something scrolls. Other touchpads glide in their driver, which stops it itself.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::MouseButton;
use gpui_util::ResultExt;
use smallvec::SmallVec;
use windows::Win32::{
    Devices::HumanInterfaceDevice::*,
    Foundation::{HANDLE, HWND},
    UI::Input::*,
};

const BUTTONS: u16 = 0x09;
const DIGITIZERS: u16 = 0x0D;
const TOUCHPAD: u16 = 0x05;
const TIP: u16 = 0x42;
/// Off for what the touchpad takes for a palm.
const CONFIDENCE: u16 = 0x47;
const CONTACT_ID: u16 = 0x51;
const CONTACT_COUNT: u16 = 0x54;

/// How long after a finger came down a press may still be its tap.
const TAP: Duration = Duration::from_millis(500);

thread_local! {
    /// The window the reports go to: a process has one target for them, and all windows are of one thread.
    static TARGET: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// Has the touchpad's reports sent to `window` (`WM_INPUT`), or no longer.
pub(crate) fn listen(window: HWND, on: bool) {
    if (TARGET.get() == window) == on {
        return;
    }
    let device = RAWINPUTDEVICE {
        usUsagePage: DIGITIZERS,
        usUsage: TOUCHPAD,
        // Also in the background: a window scrolls wherever the pointer is over it.
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { window } else { HWND::default() },
    };
    unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }.log_err();
    // Also where it failed: it is not tried again with each frame.
    TARGET.set(if on { window } else { HWND::default() });
}

/// What is known of the fingers on the touchpad.
#[derive(Default)]
pub(crate) struct Fingers {
    device: Option<(HANDLE, Layout)>,
    contacts: Contacts,
    /// The touchpad itself is pressed down, which is a click and no tap.
    pressed: bool,
}

impl Fingers {
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// Forgets the fingers: reports were not listened to for a while.
    pub fn forget(&mut self) {
        self.contacts = Contacts::default();
        self.pressed = false;
    }

    /// Reads the report of a `WM_INPUT`; whether a finger has come down.
    pub fn read(&mut self, input: HRAWINPUT) -> bool {
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let mut size = 0;
        unsafe { GetRawInputData(input, RID_INPUT, None, &mut size, header) };
        // In words of 8 bytes, as the structure has to be aligned.
        let mut data = vec![0u64; (size as usize).max(size_of::<RAWINPUT>()).div_ceil(8)];
        let read = unsafe {
            GetRawInputData(input, RID_INPUT, Some(data.as_mut_ptr().cast()), &mut size, header)
        };
        if read == u32::MAX || read < header {
            return false;
        }
        let raw = data.as_mut_ptr().cast::<RAWINPUT>();
        let (device, kind) = unsafe { ((*raw).header.hDevice, (*raw).header.dwType) };
        if kind != RIM_TYPEHID.0 {
            return false;
        }
        if self.device.as_ref().is_none_or(|(known, _)| *known != device) {
            self.device = Layout::of(device).map(|layout| (device, layout));
            self.forget();
        }
        let Some((_, layout)) = &self.device else {
            return false;
        };
        let (length, count, start) = unsafe {
            let hid = &raw const (*raw).data.hid;
            let start = (&raw const (*hid).bRawData).cast::<u8>();
            let (length, count) = ((*hid).dwSizeHid as usize, (*hid).dwCount as usize);
            (length, count, start.offset_from(raw.cast::<u8>()) as usize)
        };
        let end = start + length * count;
        if length == 0 || end > read as usize {
            return false;
        }
        let bytes = unsafe { std::slice::from_raw_parts_mut(raw.cast::<u8>(), read as usize) };
        let mut down = false;
        for report in bytes[start..end].chunks_exact_mut(length) {
            self.pressed = !layout.on(BUTTONS, 0, report).is_empty();
            if let Some((count, fingers)) = layout.fingers(report) {
                down |= self.contacts.report(count, &fingers);
            }
        }
        down
    }
}

/// How a touchpad's reports are to be read.
pub(crate) struct Layout {
    /// The device's description, in words for its alignment.
    description: Vec<u64>,
    /// The collections of a report that hold a finger each, in order.
    slots: SmallVec<[u16; 5]>,
}

impl Layout {
    pub fn of(device: HANDLE) -> Option<Self> {
        let mut size = 0;
        unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, None, &mut size) };
        if size == 0 {
            return None;
        }
        let mut description = vec![0u64; (size as usize).div_ceil(8)];
        let data = Some(description.as_mut_ptr().cast());
        let read =
            unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, data, &mut size) };
        if read == u32::MAX {
            return None;
        }
        let mut layout = Self { description, slots: SmallVec::new() };
        let mut caps = [HIDP_VALUE_CAPS::default(); 16];
        let mut found = caps.len() as u16;
        unsafe {
            HidP_GetSpecificValueCaps(
                HidP_Input,
                Some(DIGITIZERS),
                None,
                Some(CONTACT_ID),
                caps.as_mut_ptr(),
                &mut found,
                layout.description(),
            )
        }
        .ok()
        .log_err()?;
        layout.slots = caps[..(found as usize).min(caps.len())]
            .iter()
            .map(|caps| caps.LinkCollection)
            .collect();
        layout.slots.sort_unstable();
        layout.slots.dedup();
        Some(layout)
    }

    fn description(&self) -> PHIDP_PREPARSED_DATA {
        PHIDP_PREPARSED_DATA(self.description.as_ptr() as isize)
    }

    fn value(&self, slot: u16, usage: u16, report: &[u8]) -> Option<u32> {
        let mut value = 0;
        unsafe {
            HidP_GetUsageValue(
                HidP_Input,
                DIGITIZERS,
                Some(slot),
                usage,
                &mut value,
                self.description(),
                report,
            )
        }
        .is_ok()
        .then_some(value)
    }

    /// The switches of `page` that are on in `slot`; none where there are none.
    fn on(&self, page: u16, slot: u16, report: &mut [u8]) -> SmallVec<[u16; 8]> {
        let mut on = [0u16; 8];
        let mut length = on.len() as u32;
        let read = unsafe {
            HidP_GetUsages(
                HidP_Input,
                page,
                Some(slot),
                on.as_mut_ptr(),
                &mut length,
                self.description(),
                report,
            )
        };
        let length = if read.is_ok() { length as usize } else { 0 };
        on.iter().copied().take(length).collect()
    }

    /// The number of contacts that `report` gives and, of each of its slots, the contact's id if a finger is down.
    fn fingers(&self, report: &mut [u8]) -> Option<(usize, SmallVec<[Option<u32>; 5]>)> {
        let count = self.value(0, CONTACT_COUNT, report)? as usize;
        let fingers = self.slots.iter().map(|&slot| {
            let id = self.value(slot, CONTACT_ID, report)?;
            let on = self.on(DIGITIZERS, slot, report);
            (on.contains(&TIP) && on.contains(&CONFIDENCE)).then_some(id)
        });
        let fingers = fingers.collect();
        Some((count, fingers))
    }
}

/// The click that Windows makes of a tap which has stopped a scroll: the program is not to hear of it.
#[derive(Default)]
pub(crate) struct StoppingTap {
    /// When the finger came down, until its click has come.
    down: Cell<Option<Instant>>,
    /// The button whose press was kept back, until its release.
    held_back: Cell<Option<MouseButton>>,
}

impl StoppingTap {
    /// A finger came down at `now` and stopped a scroll.
    pub fn stopped(&self, now: Instant) {
        self.down.set(Some(now));
    }

    /// Whether the press of `button` is the tap's; `pressed`: the touchpad itself is pressed down.
    pub fn takes_press(&self, button: MouseButton, pressed: bool, now: Instant) -> bool {
        let taps = self
            .down
            .take()
            .is_some_and(|down| !pressed && now.duration_since(down) < TAP);
        self.held_back.set(taps.then_some(button));
        taps
    }

    /// Whether the release of `button` belongs to a press that was kept back.
    pub fn takes_release(&self, button: MouseButton) -> bool {
        let taken = self.held_back.get() == Some(button);
        if taken {
            self.held_back.set(None);
        }
        taken
    }
}

/// The fingers that are down, by the ids the touchpad gives them.
#[derive(Default)]
struct Contacts {
    /// As of the last whole frame; none before the first.
    down: Option<SmallVec<[u32; 5]>>,
    /// The frame coming in: it may take several reports, of which the first says how many contacts there are.
    frame: SmallVec<[u32; 5]>,
    missing: usize,
}

impl Contacts {
    /// Takes a report's contacts; whether a finger has come down with it. Those of the first frame were there before.
    fn report(&mut self, count: usize, slots: &[Option<u32>]) -> bool {
        if count > 0 {
            self.frame.clear();
            self.missing = count;
        }
        let here = self.missing.min(slots.len());
        self.frame.extend(slots[..here].iter().flatten().copied());
        self.missing -= here;
        if self.missing > 0 {
            return false;
        }
        let frame = std::mem::take(&mut self.frame);
        let before = self.down.replace(frame);
        let now = self.down.as_deref().unwrap_or_default();
        before.is_some_and(|before| now.iter().any(|id| !before.contains(id)))
    }
}
