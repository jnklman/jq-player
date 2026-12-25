//! The presses on the soundboard's buttons in show mode, one per finger: what they start, and what is released when
//! they end.

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DispatchPhase, MouseButton, MouseUpEvent, TouchId, TouchPhase, TouchPressEvent, canvas,
};
use jq_core::Action;
use jq_show::{ButtonId, CueId};

use super::Soundboard;

/// A button pressed in show mode.
#[derive(Clone, Copy)]
pub(super) struct Pressed {
    /// The finger that presses it; `None`: the mouse, which the first finger is too.
    pub(super) finger: Option<TouchId>,
    pub(super) button: ButtonId,
    /// The cue to release when the press ends.
    pub(super) release: Option<CueId>,
}

impl Soundboard {
    /// Show mode: a press starts the button's cue or does its action. One whose cue was deleted does too: the runner
    /// says that it is gone, as for a key. `release`: the cue to release when the press ends.
    pub(super) fn press(
        &mut self,
        finger: Option<TouchId>,
        button: ButtonId,
        does: Action,
        release: Option<CueId>,
        cx: &mut Context<Self>,
    ) {
        self.let_go(finger, cx);
        self.store.read(cx).act(does);
        self.pressed.push(Pressed { finger, button, release });
        cx.notify();
    }

    /// The press of `finger` ended. A cue that another finger still holds goes on.
    fn let_go(&mut self, finger: Option<TouchId>, cx: &mut Context<Self>) {
        let Some(at) = self.pressed.iter().position(|pressed| pressed.finger == finger) else {
            return;
        };
        let ended = self.pressed.remove(at);
        let held = self.pressed.iter().any(|pressed| pressed.release == ended.release);
        if let Some(cue) = ended.release.filter(|_| !held) {
            self.store.read(cx).act(Action::ReleaseCue(cue));
        }
        cx.notify();
    }

    /// Every press ended.
    pub(super) fn let_all_go(&mut self, cx: &mut Context<Self>) {
        if self.release_all(cx) {
            cx.notify();
        }
    }

    /// Releases every cue that is held; whether anything was pressed.
    pub(super) fn release_all(&mut self, cx: &App) -> bool {
        let pressed = std::mem::take(&mut self.pressed);
        let mut released = Vec::new();
        for cue in pressed.iter().filter_map(|pressed| pressed.release) {
            if !released.contains(&cue) {
                released.push(cue);
                self.store.read(cx).act(Action::ReleaseCue(cue));
            }
        }
        !pressed.is_empty()
    }

    /// Ends the presses, wherever the pointer or the finger is then. Always there: a press and its end may come before
    /// the next drawing.
    pub(super) fn release_listener(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let fingers = this.clone();
        let listener = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.let_go(None, cx));
                    }
                });
                window.on_mouse_event(move |e: &TouchPressEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled)
                    {
                        let _ = fingers.update(cx, |this, cx| this.let_go(Some(e.id), cx));
                    }
                });
            },
        );
        listener.absolute().size_0()
    }
}
