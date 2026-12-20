//! The popover on the audio status: the open device (its description, host, rate, channels and buffer, or why it failed
//! or was lost) and the device settings of the settings dialog's device tab: host, device (with "list again"), channels
//! and buffer. Each change is applied at once (the device is opened again), one at a time, never while cues run; a
//! locked show mode keeps the device as it is here. The settings work on a draft of the machine settings, taken when
//! the popover opens. It is 384 px wide, so "All audio settings …" and "Try again" fit in one row in German too. "More
//! settings" closes it and opens the settings dialog at the device tab.
//!
//! Missing: the device select has no tooltip with the device's description.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    ScrollHandle, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_core::LocalSettings;

use crate::assets::Icon;
use crate::audio_setup::{AudioSetup, MIN_CHANNELS, list_devices, positive_or_none, typed_channels};
use crate::errors::detail_text;
use crate::format::device_detail;
use crate::i18n::t;
use crate::model::View;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Tip, TipExt, digits_only, field, ghost, hint, icon, outline, outline_content, popover_panel,
    scrolling_panel, select, show_placeholder, text_input,
};

pub struct AudioMenu {
    store: Entity<Store>,
    focus: FocusHandle,
    draft: LocalSettings,
    setup: AudioSetup,
    /// Counts the loads, so only the latest one's answer is kept.
    loads: u64,
    /// The host whose devices are listed (or being loaded).
    listed: Option<Option<String>>,
    /// One reopen at a time: the controls wait meanwhile.
    applying: bool,
    channels: Entity<InputState>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for AudioMenu {}

impl Focusable for AudioMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What keeps the menu's controls from changing the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locks {
    /// Applying a change, or cues run (the backend reopens the device only while none does).
    pub locked: bool,
    /// Also a locked show mode.
    pub fields_locked: bool,
    pub busy: bool,
}

impl Locks {
    pub fn of(view: &View, running: bool, applying: bool) -> Self {
        let locked = applying || running;
        Self { locked, fields_locked: locked || view.show.show_mode_locked, busy: running }
    }
}

fn channels_text(channels: Option<u16>) -> String {
    channels.map(|channels| channels.to_string()).unwrap_or_default()
}

impl AudioMenu {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = store.read(cx).show.as_ref().map(|show| show.view.settings.clone()).unwrap_or_default();
        let channels = cx
            .new(|cx| digits_only(InputState::new(window, cx).default_value(channels_text(draft.channels))));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&channels, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.draft.channels = typed_channels(&input.read(cx).value());
                    cx.notify();
                }
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let shown = channels_text(this.draft.channels);
                    if input.read(cx).value().as_ref() != shown {
                        input.update(cx, |input, cx| input.set_value(shown, window, cx));
                    }
                    this.apply(cx);
                }
                _ => {}
            }),
        ];
        let mut menu = Self {
            store,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            draft,
            setup: AudioSetup::default(),
            loads: 0,
            listed: None,
            applying: false,
            channels,
            _subscriptions: subscriptions,
        };
        menu.load(cx);
        menu
    }

    /// Lists the draft host's devices; only the latest load's answer is kept. A failure is an error notice.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.loads += 1;
        let mine = self.loads;
        let host = self.draft.host.clone();
        self.listed = Some(host.clone());
        self.setup.loading = true;
        cx.notify();
        let listing = cx.background_executor().spawn(async move { list_devices(host) });
        cx.spawn(async move |this, cx| {
            let listed = listing.await;
            let _ = this.update(cx, |this, cx| {
                if mine != this.loads {
                    return;
                }
                this.setup.loading = false;
                match listed {
                    Ok(devices) => this.setup.devices = Some(devices),
                    Err(e) => {
                        this.setup.devices = None;
                        this.store.update(cx, |store, cx| store.fail(e, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lists the draft host's devices if another host's are listed (after the draft was set back).
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.listed.as_ref() != Some(&self.draft.host) {
            self.load(cx);
        }
    }

    fn locks(&self, cx: &App) -> Option<Locks> {
        let store = self.store.read(cx);
        let show = store.show.as_ref()?;
        let running =
            !store.state.active.is_empty() || !store.state.waiting.is_empty() || !store.state.gaps.is_empty();
        Some(Locks::of(&show.view, running, self.applying))
    }

    /// Applies the draft's device fields; a failed device is opened again even unchanged. Channels that do not fit
    /// stay in the draft, unapplied. Afterwards the draft is what the backend runs (also after a refusal).
    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(locks) = self.locks(cx) else {
            return;
        };
        let store = self.store.read(cx);
        let Some(view) = store.show.as_ref().map(|show| &show.view) else {
            return;
        };
        let changed = AudioSetup::audio_changed(&self.draft, view);
        if locks.locked
            || self.setup.too_many_channels(&self.draft, view)
            || (!changed && view.audio_error.is_none())
        {
            return;
        }
        let settings = LocalSettings {
            host: self.draft.host.clone(),
            device: self.draft.device.clone(),
            channels: self.draft.channels,
            buffer_frames: self.draft.buffer_frames,
            ..view.settings.clone()
        };
        let answer = store.request(|reply| Request::SetSettings(Box::new(settings), reply), cx);
        self.applying = true;
        cx.notify();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            // Not inside an update of the menu: `settle` updates it, at once where the view is there already.
            let menu = this.clone();
            let settle = move |store: &mut Store, cx: &mut Context<Store>| {
                let settings = store.show.as_ref().map(|show| show.view.settings.clone());
                let _ = menu.update(cx, |menu, cx| menu.settle(settings, cx));
            };
            store.update(cx, |store, cx| match answer {
                Some(Ok(revision)) => store.when_shown(revision, settle, cx),
                Some(Err(e)) => {
                    store.fail(e, cx);
                    settle(store, cx);
                }
                None => settle(store, cx),
            });
        })
        .detach();
    }

    /// After applying: the draft becomes what runs; a refused host change lists the old host's devices again.
    fn settle(&mut self, settings: Option<LocalSettings>, cx: &mut Context<Self>) {
        self.applying = false;
        if let Some(settings) = settings {
            self.draft = settings;
            self.follow(cx);
        }
        cx.notify();
    }

    /// The channels field holds fewer than can be set; leaving it makes it [`MIN_CHANNELS`].
    fn typed_too_few(&self, cx: &App) -> bool {
        let typed = self.channels.read(cx).value();
        positive_or_none(&typed).is_some_and(|channels| channels < MIN_CHANNELS)
    }

    fn reset_channels_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = channels_text(self.draft.channels);
        if self.channels.read(cx).value().as_ref() != shown {
            self.channels.update(cx, |input, cx| input.set_value(shown, window, cx));
        }
    }
}

impl Render for AudioMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = popover_panel("audio-panel", t!("header.audio_title"), &self.focus, cx).w(space(96.0));
        let Some(locks) = self.locks(cx) else {
            return panel.test_support();
        };
        show_placeholder(&self.channels, t!("device.default"), window, cx);
        // The channels field shows the draft whenever it is not being typed in (a host change clears it).
        if !self.channels.focus_handle(cx).is_focused(window) {
            self.reset_channels_field(window, cx);
        }
        let store = self.store.read(cx);
        let Some(view) = store.show.as_ref().map(|show| &show.view) else {
            return panel.test_support();
        };
        let audio = &view.audio;
        let muted = rgb(color::MUTED_FOREGROUND);

        let lock_note = view.show.show_mode_locked.then(|| {
            div()
                .flex()
                .items_center()
                .gap(space(1.5))
                .text(text::XS)
                .text_color(muted)
                .child(div().flex().flex_none().child(icon(Icon::LockSimple, px(16.0))))
                .child(t!("header.audio_show_locked"))
        });

        let mut device = div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(div().font_weight(FontWeight::MEDIUM).child(t!("header.audio_title")));
        if let Some(error) = &view.audio_error {
            device = device.child(
                div()
                    .text(text::XS)
                    .text_color(rgb(color::STOP_SOFT))
                    .child(t!("header.audio_unavailable", error = detail_text(error))),
            );
        } else {
            let mut format = format!(
                "{} · {} Hz · {}",
                audio.host,
                audio.sample_rate,
                t!("header.channels", count = audio.channels)
            );
            if let Some(frames) = view.audio_frames {
                let latency = AudioSetup::latency(frames, view);
                format = format!("{format} · {}", t!("device.frames", frames = frames, latency = latency));
            }
            device = device
                .child(
                    div()
                        .text(text::XS)
                        .text_color(rgb(color::FG_2))
                        .child(device_detail(&audio.device_detail)),
                )
                .child(hint(format))
                .children(view.audio_lost.as_ref().map(|lost| {
                    div()
                        .text(text::XS)
                        .text_color(rgb(color::STOP_SOFT))
                        .child(t!("header.audio_lost", reason = detail_text(lost)))
                }));
        }

        let disabled = locks.fields_locked;
        let menu = cx.entity().downgrade();
        let host = select(
            "audio-host",
            self.setup.host_choices(&self.draft),
            &self.draft.host.clone().unwrap_or_default(),
            disabled,
            t!("device.host"),
            move |host, _, cx| {
                let _ = menu.update(cx, |menu, cx| {
                    AudioSetup::set_host(&mut menu.draft, &host);
                    menu.load(cx);
                    menu.apply(cx);
                });
            },
        );
        let menu = cx.entity().downgrade();
        let device_select = select(
            "audio-device",
            self.setup.device_choices(&self.draft, view),
            &self.draft.device.clone().unwrap_or_default(),
            disabled || self.setup.loading,
            t!("midi_fields.device"),
            move |device, _, cx| {
                let _ = menu.update(cx, |menu, cx| {
                    menu.setup.set_device(&mut menu.draft, &device);
                    menu.apply(cx);
                });
            },
        );
        let reload_enabled = !disabled && !self.setup.loading;
        let reload = ghost("reload-devices", reload_enabled)
            .accessibility_label(t!("device.reload"))
            .size(space(7.0))
            .flex_none()
            .rounded(radius::MD)
            .with_tip(Tip::new(t!("device.reload_tip")))
            .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
            .child(icon(Icon::ArrowClockwise, px(19.2)));
        let menu = cx.entity().downgrade();
        let buffer = select(
            "audio-buffer",
            self.setup.buffer_choices(&self.draft, view),
            &self.setup.buffer_value(&self.draft),
            disabled || self.setup.host_sets_buffer(&self.draft),
            t!("device.buffer"),
            move |frames, _, cx| {
                let _ = menu.update(cx, |menu, cx| {
                    AudioSetup::set_buffer(&mut menu.draft, &frames);
                    menu.apply(cx);
                });
            },
        );
        let status = if locks.busy {
            div().text(text::XS).text_color(rgb(color::FADE_SOFT)).child(t!("header.audio_busy"))
        } else if self.setup.too_many_channels(&self.draft, view) {
            let count = self.setup.main_max(&self.draft, view).unwrap_or(0);
            div()
                .text(text::XS)
                .text_color(rgb(color::STOP_SOFT))
                .child(t!("device.only_channels", count = count))
        } else if self.typed_too_few(cx) {
            hint(t!("device.min_channels", count = MIN_CHANNELS))
        } else {
            hint(t!("device.description"))
        };
        let fields = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(space(3.0))
            .child(field(t!("device.host"), host))
            .child(field(
                t!("midi_fields.device"),
                div().flex().items_center().gap(space(1.0)).child(device_select).child(reload),
            ))
            .child(
                div()
                    .flex()
                    .gap(space(2.0))
                    .child(div().w(space(24.0)).flex_none().child(field(
                        t!("device.channels"),
                        text_input(&self.channels, disabled).aria_label(t!("device.channels")),
                    )))
                    .child(div().flex_1().min_w_0().child(field(t!("device.buffer"), buffer))),
            )
            .child(status);

        let retry = view.audio_error.is_some().then(|| {
            outline("audio-retry", !locks.locked)
                .accessibility_label(t!("header.audio_retry"))
                .min_h(space(7.0))
                .px(space(2.5))
                .rounded(radius::MD)
                .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                .child(outline_content().text(text::XS).child(t!("header.audio_retry")))
        });
        // Closes the menu and opens the settings dialog at the device tab.
        let more = ghost("audio-more", true)
            .accessibility_label(t!("header.audio_more"))
            .min_h(space(7.0))
            .px(space(2.5))
            .rounded(radius::MD)
            .on_click(cx.listener(|this, _, _, cx| {
                cx.emit(DismissEvent);
                let tab = Some(crate::dialogs::settings::SettingsTab::Device);
                this.store
                    .update(cx, |store, cx| store.open_dialog(crate::dialogs::DialogKind::Settings(tab), cx));
            }))
            .child(outline_content().text(text::XS).child(t!("header.audio_more")));

        let content = lock_note.into_iter().map(IntoElement::into_any_element).chain([
            device.into_any_element(),
            fields.into_any_element(),
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space(2.0))
                .child(more)
                .children(retry)
                .into_any_element(),
        ]);
        scrolling_panel("audio-panel", t!("header.audio_title"), &self.focus, &self.scroll, content, cx)
            .w(space(96.0))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_cues_and_a_locked_show_mode_keep_the_device() {
        let mut view = View::default();
        assert_eq!(
            Locks::of(&view, false, false),
            Locks { locked: false, fields_locked: false, busy: false }
        );
        assert_eq!(Locks::of(&view, true, false), Locks { locked: true, fields_locked: true, busy: true });
        assert!(Locks::of(&view, false, true).locked, "one change at a time");
        view.show.show_mode_locked = true;
        let locks = Locks::of(&view, false, false);
        assert!(!locks.locked && locks.fields_locked, "retry still works");
    }

    /// The channels field, made once, reads as the language now is.
    #[gpui_kit::test]
    fn the_field_follows_the_language(cx: &mut gpui_kit::TestAppContext) {
        use jq_backend::channel::Backend;

        use crate::model::ShowModel;

        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        crate::i18n::testing::follows_the_language(cx, |window, cx| {
            AudioMenu::new(store.clone(), window, cx)
        });
    }

    /// One channel typed is told to be too few, and sent as two, which the backend takes.
    #[gpui_kit::test]
    fn one_channel_typed_becomes_two(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use jq_backend::backend::Request;
        use jq_backend::channel::Backend;

        use crate::model::ShowModel;

        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        let window = cx.add_window(|window, cx| AudioMenu::new(store, window, cx));
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window.update(cx, |menu, window, cx| window.focus(&menu.channels.focus_handle(cx), cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.input("1", cx)).unwrap();
        cx.run_until_parked();
        assert!(window.read_with(cx, |menu, cx| menu.typed_too_few(cx)).unwrap());
        cx.update_window(window.into(), |_, window, cx| window.press("enter", cx)).unwrap();
        let sent: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::SetSettings(settings, _) => Some(settings.channels),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [Some(2)]);
        let shown = window.read_with(cx, |menu, cx| menu.channels.read(cx).value().to_string()).unwrap();
        assert_eq!(shown, "2");
    }

    /// A refused device change settles the menu from the store's answer without updating the menu inside its own
    /// update (choosing a host crashed the app that way).
    #[gpui_kit::test]
    fn a_refused_host_change_settles_the_menu(cx: &mut gpui_kit::TestAppContext) {
        use std::time::Duration;

        use jq_backend::backend::Request;
        use jq_backend::channel::Backend;
        use jq_backend::error::{AppError, Error};

        use crate::model::ShowModel;

        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        let window = cx.add_window(|window, cx| AudioMenu::new(store.clone(), window, cx));
        window
            .update(cx, |menu, _, cx| {
                menu.draft.host = Some("Elsewhere".into());
                menu.apply(cx);
                assert!(menu.applying);
            })
            .unwrap();
        let reply = rx.try_iter().find_map(|request| match request {
            Request::SetSettings(_, reply) => Some(reply),
            _ => None,
        });
        reply.expect("the change is sent").send(Err(Error::from(AppError::NoShow))).unwrap();
        cx.executor().allow_parking();
        for _ in 0..50 {
            cx.run_until_parked();
            if !window.update(cx, |menu, _, _| menu.applying).unwrap() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (applying, host) =
            window.update(cx, |menu, _, _| (menu.applying, menu.draft.host.clone())).unwrap();
        assert!(!applying, "settled");
        assert_eq!(host, None, "the draft is what runs again");
        assert!(!store.read_with(cx, |store, _| store.notices.shown().is_empty()), "the refusal is shown");
    }
}
