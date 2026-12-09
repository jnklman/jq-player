//! What a text field holds and sends only when it is left (blur or Enter), as the web UI's inputs do on `change`.
//!
//! GPUI tells an input that it lost the focus only at the end of the next frame's draw. A click that ends editing
//! and asks the backend for something at once (the switch to show mode) would send its request before the field
//! sends its text, and the backend would refuse that text (the web UI's input blurs on the button's `mousedown`,
//! before the click). So the focused field registers here how it sends what was typed, and such a click calls
//! [`commit_typing`] first: it sends the text now and leaves the field, whose blur then sends nothing more. A save
//! ([`commit_typing_in_place`], `commitTyping`) sends it and leaves the focus where it is: the blur sends nothing more
//! unless more is typed first.

use std::rc::Rc;

use gpui_kit::component::input::InputEvent;
use gpui_kit::{App, Context, EntityId, Global, Window};

type Commit = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Default)]
struct Typing {
    /// The focused input (the entity that emits its events) and how its field sends what was typed.
    field: Option<(EntityId, Commit)>,
    /// The input whose text [`commit_typing`] sent: its coming blur sends nothing, unless more was typed since.
    sent: Option<EntityId>,
}

impl Global for Typing {}

/// For a field's subscription to its `input`'s events, a field that sends what was typed with `commit` when it is
/// left: registers it while the input has the focus. True for the blur the field sends on, false for every other
/// event and for the blur after [`commit_typing`] sent the text already.
pub fn sends_on_blur<T: 'static>(
    input: EntityId,
    event: &InputEvent,
    commit: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> bool {
    match event {
        InputEvent::Focus => {
            let field = cx.weak_entity();
            let commit: Commit = Rc::new(move |window, cx| {
                // Gone with its region: it sent what it had as it went.
                let _ = field.update(cx, |field, cx| commit(field, window, cx));
            });
            let typing = cx.default_global::<Typing>();
            typing.field = Some((input, commit));
            if typing.sent == Some(input) {
                typing.sent = None;
            }
            false
        }
        InputEvent::Blur => {
            let typing = cx.default_global::<Typing>();
            if typing.field.as_ref().is_some_and(|(id, _)| *id == input) {
                typing.field = None;
            }
            typing.sent.take_if(|sent| *sent == input).is_none()
        }
        // Typed after the text was sent: the blur sends again.
        InputEvent::Change => {
            if cx.try_global::<Typing>().is_some_and(|typing| typing.sent == Some(input)) {
                cx.global_mut::<Typing>().sent = None;
            }
            false
        }
        _ => false,
    }
}

/// Sends what the focused field typed and leaves it; nothing without one. For a control whose request would make
/// that text arrive too late.
pub fn commit_typing(window: &mut Window, cx: &mut App) {
    if commit_field(window, cx) {
        cx.global_mut::<Typing>().field = None;
        window.blur(cx);
    }
}

/// Sends what the focused field typed and leaves the focus in it, so typing goes on (`commitTyping` before a save);
/// nothing without one.
pub fn commit_typing_in_place(window: &mut Window, cx: &mut App) {
    commit_field(window, cx);
}

/// Sends what the focused field typed and marks it sent, so its blur sends nothing unless more is typed first; whether
/// a field had the focus.
fn commit_field(window: &mut Window, cx: &mut App) -> bool {
    let Some((input, commit)) = cx.try_global::<Typing>().and_then(|typing| typing.field.clone()) else {
        return false;
    };
    // Its own changes to the text (a number put into its shape) come before the mark.
    commit(window, cx);
    cx.global_mut::<Typing>().sent = Some(input);
    true
}
