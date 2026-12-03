//! The audio device's status in the header (the trigger of `AudioMenu.svelte`): a dot (green, red when the device
//! failed or was lost), the device's short name, its rate and channels; details in the tooltip. A click opens the
//! audio menu (`audio_menu.rs`).

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{App, div, px, rgb};

use crate::errors::detail_text;
use crate::format::{device_detail, number, short_device};
use crate::i18n::t;
use crate::model::View;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{Side, Tip, TipExt, button};

/// What the header says about the device.
#[derive(Debug, PartialEq)]
pub struct AudioStatus {
    /// The device failed or was lost.
    pub fault: bool,
    pub device: String,
    /// " · 48 kHz · 2 Kan." without its leading separator: "· 48 kHz · 2 Kan.".
    pub format: String,
    pub tip: String,
}

impl AudioStatus {
    pub fn of(view: &View) -> Self {
        let audio = &view.audio;
        let tip = if let Some(error) = &view.audio_error {
            detail_text(error)
        } else if let Some(lost) = &view.audio_lost {
            t!("header.audio_lost", reason = detail_text(lost))
        } else {
            let channels = t!("header.channels", count = audio.channels);
            format!(
                "{}\n{} · {} Hz · {channels} · {}",
                device_detail(&audio.device_detail),
                audio.host,
                audio.sample_rate,
                audio.sample_format
            )
        };
        Self {
            fault: view.audio_error.is_some() || view.audio_lost.is_some(),
            device: short_device(&audio.device),
            format: format!(
                "· {} kHz · {} {}",
                number(f64::from(audio.sample_rate) / 1000.0, None),
                audio.channels,
                t!("header.ch")
            ),
            tip,
        }
    }
}

/// The trigger: `flex max-w-80 min-w-0 items-center gap-1.5` in the header's `text-xs text-muted-foreground`.
pub fn audio_status(status: AudioStatus, cx: &App) -> Button {
    let dot = rgb(if status.fault { color::STOP_SOFT } else { color::GO });
    button("audio", color::MUTED_FOREGROUND, None, cx)
        .accessibility_label(t!("header.audio_device", name = status.device.as_str()))
        .min_w_0()
        .max_w(px(320.0))
        .with_tip(Tip::new(status.tip).side(Side::Bottom))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space(1.5))
                .text(text::XS)
                .child(div().size(space(2.0)).flex_none().rounded(radius::FULL).bg(dot))
                .child(div().min_w_0().truncate().child(status.device))
                .child(div().flex_none().child(status.format)),
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::OutputInfo;

    fn view() -> View {
        View {
            audio: OutputInfo {
                host: "ALSA".into(),
                device: "Speakers (USB Audio)".into(),
                device_detail: "USB Audio CODEC".into(),
                sample_rate: 44100,
                channels: 2,
                max_channels: Some(2),
                sample_format: "F32".into(),
            },
            ..View::default()
        }
    }

    #[test]
    fn a_working_device() {
        let status = AudioStatus::of(&view());
        assert!(!status.fault);
        assert_eq!(status.device, "Speakers");
        assert!(status.format.contains(" kHz · 2 "), "{}", status.format);
        assert!(status.tip.starts_with("USB Audio CODEC\nALSA · 44100 Hz · "), "{}", status.tip);
        assert!(status.tip.ends_with(" · F32"));
    }

    #[test]
    fn a_failed_or_lost_device_turns_red() {
        let mut failed = view();
        failed.audio_error = Some(json!("busy"));
        let status = AudioStatus::of(&failed);
        assert!(status.fault);
        assert_eq!(status.tip, "busy");
        let mut lost = view();
        lost.audio_lost = Some(json!("unplugged"));
        let status = AudioStatus::of(&lost);
        assert!(status.fault);
        assert!(status.tip.contains("unplugged"), "{}", status.tip);
    }
}
