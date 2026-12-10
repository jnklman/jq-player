//! jq-player patch: fingers that take hold of an element which takes touch drags itself
//! (`InteractiveElement::touch_drag`): what they do as mouse events, as the web's `touch-action: none` leaves them to
//! the element. All other fingers are Direct Manipulation's (`direct_manipulation.rs`).

use std::time::{Duration, Instant};

use gpui::{MouseButton, Pixels, Point, TouchPhase};

/// How far a finger moves before it drags; until then it may be a tap, and a second finger makes it a pinch.
const SLOP: f64 = 6.0;
/// A finger held this long without moving is a right click when it lifts, as Windows makes it one.
const LONG_PRESS: Duration = Duration::from_millis(500);
/// Taps this close together count as a double click; a finger does not hit the same pixel twice.
const DOUBLE_TAP: f64 = 20.0;
/// The least distance between two fingers that a pinch reckons with.
const LEAST_SPREAD: f64 = 10.0;

/// What to tell the window; positions are its logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TouchAction {
    Down {
        button: MouseButton,
        position: Point<Pixels>,
        /// A tap's place for counting double clicks. `None`: a drag begins, always a single click.
        tap: Option<Point<Pixels>>,
    },
    Move {
        position: Point<Pixels>,
        /// `false`: the drag was cancelled; the app takes a move without the button as a drag that ended unheard.
        pressed: bool,
    },
    Up {
        button: MouseButton,
        position: Point<Pixels>,
    },
    Pinch {
        position: Point<Pixels>,
        delta: f32,
        phase: TouchPhase,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Contact {
    id: u32,
    position: Point<Pixels>,
}

#[derive(Debug, Default)]
enum Gesture {
    #[default]
    None,
    /// The finger is down and has not moved yet.
    Pressed { finger: Contact, since: Instant },
    Dragging(Contact),
    Pinching {
        fingers: [Contact; 2],
        center: Point<Pixels>,
        spread: f64,
    },
}

/// The fingers on one window that are not Direct Manipulation's.
#[derive(Debug, Default)]
pub(crate) struct Touches {
    gesture: Gesture,
    /// Every finger taken, also those that no longer do anything.
    fingers: Vec<u32>,
    last_tap: Option<Point<Pixels>>,
}

impl Touches {
    /// A finger came down; `claimed`: on an element that takes touch drags. Says whether it is taken here: a gesture
    /// belongs to whoever has its first finger (`first`), so both fingers of a pinch go the same way.
    pub(crate) fn down(
        &mut self,
        finger: u32,
        position: Point<Pixels>,
        now: Instant,
        first: bool,
        claimed: bool,
    ) -> (bool, Vec<TouchAction>) {
        let mut actions = Vec::new();
        if first {
            // The end of what came before was not heard.
            actions = self.cancel_gesture();
            self.fingers.clear();
            if !claimed {
                return (false, actions);
            }
        } else if self.fingers.is_empty() {
            return (false, actions);
        }
        self.fingers.push(finger);
        let contact = Contact {
            id: finger,
            position,
        };
        if first {
            self.gesture = Gesture::Pressed {
                finger: contact,
                since: now,
            };
        } else if let Gesture::Pressed { finger: first, .. } = self.gesture {
            let center = first.position + (position - first.position) * 0.5;
            self.gesture = Gesture::Pinching {
                fingers: [first, contact],
                center,
                spread: spread(first, contact),
            };
            actions.push(TouchAction::Pinch {
                position: center,
                delta: 0.0,
                phase: TouchPhase::Started,
            });
        }
        // A further finger during a drag or a pinch does nothing.
        (true, actions)
    }

    /// A finger moved. `None`: not one taken here.
    pub(crate) fn moved(
        &mut self,
        finger: u32,
        position: Point<Pixels>,
    ) -> Option<Vec<TouchAction>> {
        if !self.fingers.contains(&finger) {
            return None;
        }
        let mut actions = Vec::new();
        match &mut self.gesture {
            Gesture::Pressed { finger: pressed, .. } if pressed.id == finger => {
                let start = pressed.position;
                if (position - start).magnitude() > SLOP {
                    self.last_tap = None;
                    self.gesture = Gesture::Dragging(Contact {
                        id: finger,
                        position,
                    });
                    actions.extend([
                        TouchAction::Down {
                            button: MouseButton::Left,
                            position: start,
                            tap: None,
                        },
                        TouchAction::Move {
                            position,
                            pressed: true,
                        },
                    ]);
                }
            }
            Gesture::Dragging(dragging) if dragging.id == finger => {
                if dragging.position != position {
                    dragging.position = position;
                    actions.push(TouchAction::Move {
                        position,
                        pressed: true,
                    });
                }
            }
            Gesture::Pinching {
                fingers,
                center,
                spread: last,
            } => {
                if let Some(contact) = fingers.iter_mut().find(|contact| contact.id == finger) {
                    contact.position = position;
                    let now = spread(fingers[0], fingers[1]);
                    if now != *last {
                        actions.push(TouchAction::Pinch {
                            position: *center,
                            delta: (now / *last - 1.0) as f32,
                            phase: TouchPhase::Moved,
                        });
                        *last = now;
                    }
                }
            }
            _ => {}
        }
        Some(actions)
    }

    /// A finger lifted. `None`: not one taken here.
    pub(crate) fn up(
        &mut self,
        finger: u32,
        position: Point<Pixels>,
        now: Instant,
    ) -> Option<Vec<TouchAction>> {
        let mut actions = self.moved(finger, position)?;
        self.fingers.retain(|other| *other != finger);
        match self.gesture {
            Gesture::Pressed {
                finger: pressed,
                since,
            } if pressed.id == finger => {
                self.gesture = Gesture::None;
                let position = pressed.position;
                let (button, tap) = if now.saturating_duration_since(since) >= LONG_PRESS {
                    self.last_tap = None;
                    (MouseButton::Right, position)
                } else {
                    let tap = self
                        .last_tap
                        .filter(|last| (position - *last).magnitude() <= DOUBLE_TAP)
                        .unwrap_or(position);
                    self.last_tap = Some(tap);
                    (MouseButton::Left, tap)
                };
                actions.extend([
                    TouchAction::Down {
                        button,
                        position,
                        tap: Some(tap),
                    },
                    TouchAction::Up { button, position },
                ]);
            }
            Gesture::Dragging(dragging) if dragging.id == finger => {
                self.gesture = Gesture::None;
                // Once more where it ends: an element whose drag begins with the first move takes its place from the
                // next one.
                actions.extend([
                    TouchAction::Move {
                        position,
                        pressed: true,
                    },
                    TouchAction::Up {
                        button: MouseButton::Left,
                        position,
                    },
                ]);
            }
            Gesture::Pinching { fingers, .. }
                if fingers.iter().any(|contact| contact.id == finger) =>
            {
                actions.extend(self.cancel_gesture());
            }
            _ => {}
        }
        Some(actions)
    }

    /// The system took a finger away (`WM_POINTERCAPTURECHANGED`). `None`: not one taken here.
    pub(crate) fn cancelled(&mut self, finger: u32) -> Option<Vec<TouchAction>> {
        if !self.fingers.contains(&finger) {
            return None;
        }
        self.fingers.retain(|other| *other != finger);
        let holds = match &self.gesture {
            Gesture::None => false,
            Gesture::Pressed { finger: contact, .. } | Gesture::Dragging(contact) => {
                contact.id == finger
            }
            Gesture::Pinching { fingers, .. } => {
                fingers.iter().any(|contact| contact.id == finger)
            }
        };
        Some(if holds {
            self.cancel_gesture()
        } else {
            Vec::new()
        })
    }

    /// Whether a finger drags: the mouse is not listened to meanwhile, as a move of it would end the drag.
    pub(crate) fn is_dragging(&self) -> bool {
        matches!(self.gesture, Gesture::Dragging(_))
    }

    fn cancel_gesture(&mut self) -> Vec<TouchAction> {
        match std::mem::take(&mut self.gesture) {
            Gesture::None | Gesture::Pressed { .. } => Vec::new(),
            Gesture::Dragging(Contact { position, .. }) => vec![
                TouchAction::Move {
                    position,
                    pressed: false,
                },
                TouchAction::Up {
                    button: MouseButton::Left,
                    position,
                },
            ],
            Gesture::Pinching { center, .. } => vec![TouchAction::Pinch {
                position: center,
                delta: 0.0,
                phase: TouchPhase::Ended,
            }],
        }
    }
}

fn spread(a: Contact, b: Contact) -> f64 {
    (a.position - b.position).magnitude().max(LEAST_SPREAD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn down(button: MouseButton, position: Point<Pixels>, tap: Option<Point<Pixels>>) -> TouchAction {
        TouchAction::Down {
            button,
            position,
            tap,
        }
    }

    fn moved(position: Point<Pixels>, pressed: bool) -> TouchAction {
        TouchAction::Move { position, pressed }
    }

    fn up(button: MouseButton, position: Point<Pixels>) -> TouchAction {
        TouchAction::Up { button, position }
    }

    fn pinch(position: Point<Pixels>, delta: f32, phase: TouchPhase) -> TouchAction {
        TouchAction::Pinch {
            position,
            delta,
            phase,
        }
    }

    const LEFT: MouseButton = MouseButton::Left;

    #[test]
    fn a_finger_drags_from_where_it_came_down() {
        let now = Instant::now();
        let mut touches = Touches::default();
        assert_eq!(touches.down(1, at(10.0, 10.0), now, true, true), (true, vec![]));
        assert_eq!(touches.moved(1, at(14.0, 10.0)), Some(vec![]), "still a tap");
        assert!(!touches.is_dragging());
        let far = at(30.0, 10.0);
        assert_eq!(
            touches.moved(1, far),
            Some(vec![down(LEFT, at(10.0, 10.0), None), moved(far, true)])
        );
        assert!(touches.is_dragging());
        assert_eq!(touches.moved(1, far), Some(vec![]), "not moved");
        let end = at(40.0, 12.0);
        assert_eq!(
            touches.up(1, end, now),
            Some(vec![moved(end, true), moved(end, true), up(LEFT, end)])
        );
        assert!(!touches.is_dragging());
        assert_eq!(touches.moved(1, far), None, "lifted");
    }

    #[test]
    fn a_tap_is_a_click_and_a_long_press_a_right_click() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let (here, near) = (at(10.0, 10.0), at(22.0, 10.0));
        touches.down(1, here, now, true, true);
        assert_eq!(
            touches.up(1, at(12.0, 10.0), now),
            Some(vec![down(LEFT, here, Some(here)), up(LEFT, here)])
        );
        // A second tap near it counts at the first one's place.
        touches.down(2, near, now, true, true);
        assert_eq!(
            touches.up(2, near, now),
            Some(vec![down(LEFT, near, Some(here)), up(LEFT, near)])
        );
        touches.down(3, near, now, true, true);
        assert_eq!(
            touches.up(3, near, now + LONG_PRESS),
            Some(vec![
                down(MouseButton::Right, near, Some(near)),
                up(MouseButton::Right, near)
            ])
        );
    }

    #[test]
    fn a_finger_elsewhere_is_left_to_the_system() {
        let now = Instant::now();
        let mut touches = Touches::default();
        assert_eq!(touches.down(1, at(0.0, 0.0), now, true, false), (false, vec![]));
        // Its second finger too, wherever it lands.
        assert_eq!(touches.down(2, at(50.0, 0.0), now, false, true), (false, vec![]));
        assert_eq!(touches.moved(2, at(60.0, 0.0)), None);
        assert_eq!(touches.up(2, at(60.0, 0.0), now), None);
        assert_eq!(touches.cancelled(1), None);
    }

    #[test]
    fn a_second_finger_makes_it_a_pinch() {
        let now = Instant::now();
        let mut touches = Touches::default();
        touches.down(1, at(0.0, 0.0), now, true, true);
        let center = at(50.0, 0.0);
        assert_eq!(
            touches.down(2, at(100.0, 0.0), now, false, false),
            (true, vec![pinch(center, 0.0, TouchPhase::Started)])
        );
        assert_eq!(
            touches.moved(2, at(150.0, 0.0)),
            Some(vec![pinch(center, 0.5, TouchPhase::Moved)])
        );
        assert_eq!(
            touches.moved(1, at(75.0, 0.0)),
            Some(vec![pinch(center, -0.5, TouchPhase::Moved)])
        );
        assert_eq!(
            touches.up(1, at(75.0, 0.0), now),
            Some(vec![pinch(center, 0.0, TouchPhase::Ended)])
        );
        // The finger left over does nothing more, nor one that joins it.
        assert_eq!(touches.moved(2, at(0.0, 90.0)), Some(vec![]));
        assert_eq!(touches.down(3, at(0.0, 0.0), now, false, true), (true, vec![]));
        assert_eq!(touches.up(3, at(0.0, 0.0), now), Some(vec![]));
        assert_eq!(touches.up(2, at(0.0, 90.0), now), Some(vec![]));
        assert_eq!(touches.down(4, at(0.0, 0.0), now, false, true), (false, vec![]));
    }

    #[test]
    fn a_second_finger_leaves_a_drag_alone() {
        let now = Instant::now();
        let mut touches = Touches::default();
        touches.down(1, at(0.0, 0.0), now, true, true);
        touches.moved(1, at(20.0, 0.0));
        assert_eq!(touches.down(2, at(100.0, 0.0), now, false, false), (true, vec![]));
        assert_eq!(touches.moved(2, at(150.0, 0.0)), Some(vec![]));
        assert_eq!(touches.cancelled(2), Some(vec![]));
        assert_eq!(
            touches.moved(1, at(30.0, 0.0)),
            Some(vec![moved(at(30.0, 0.0), true)])
        );
    }

    #[test]
    fn a_finger_taken_away_drops_nothing() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let end = at(20.0, 0.0);
        let cancelled = vec![moved(end, false), up(LEFT, end)];
        touches.down(1, at(0.0, 0.0), now, true, true);
        touches.moved(1, end);
        assert_eq!(touches.cancelled(1), Some(cancelled.clone()));
        assert_eq!(touches.up(1, end, now), None);
        // Nor does one whose end was not heard when the next comes down.
        touches.down(2, at(0.0, 0.0), now, true, true);
        touches.moved(2, end);
        assert_eq!(touches.down(3, at(0.0, 0.0), now, true, false), (false, cancelled));
        assert!(!touches.is_dragging());
        // A finger that had not moved yet has done nothing.
        touches.down(4, at(0.0, 0.0), now, true, true);
        assert_eq!(touches.cancelled(4), Some(vec![]));
    }
}
