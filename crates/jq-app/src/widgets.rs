//! Small pieces several regions draw.

use gpui_kit::prelude::*;
use gpui_kit::{SharedString, div, px, relative, rgb};

use crate::theme::{color, radius};

/// A progress bar (`bar` in `app/src/lib/ui.ts`): a track with a fill of `fraction` in `fill`.
pub fn progress(fraction: f64, fill: u32) -> impl IntoElement {
    div().h(px(6.0)).w_full().overflow_hidden().rounded(radius::FULL).bg(rgb(color::LINE)).child(
        div().h_full().rounded(radius::FULL).bg(rgb(fill)).w(relative(fraction.clamp(0.0, 1.0) as f32)),
    )
}

/// `m:ss.d`, like the web UI's `fmtClock`.
pub fn clock(secs: f64) -> SharedString {
    let tenths = (secs.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_shows_minutes_seconds_and_tenths() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(-3.0), "0:00.0");
        assert_eq!(clock(83.47), "1:23.4");
        assert_eq!(clock(3600.0), "60:00.0");
    }
}
