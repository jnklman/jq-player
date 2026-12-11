//! jq-player patch: fingers that take hold of an element which takes touch drags itself
//! (`InteractiveElement::touch_drag`): what they do as mouse events, as the web's `touch-action: none` leaves them to
//! the element; and fingers on one that is pressed and held (`InteractiveElement::touch_press`). All other fingers are
//! Direct Manipulation's (`direct_manipulation.rs`).

use std::time::{Duration, Instant};

use gpui::{MouseButton, Pixels, Point, TouchClaim, TouchPhase};

/// How far a finger moves before it drags; until then it may be a tap, and a second finger makes it a pinch.
const SLOP: f64 = 6.0;
/// How long a finger rests on an element that is pressed, in an area that scrolls, before it presses.
pub(crate) const HOLD: Duration = Duration::from_millis(150);
/// How far such a finger may slip and still press the element when it lifts. Direct Manipulation takes one that scrolls
/// away before that.
const TAP_SLIP: f64 = 20.0;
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
    /// Direct Manipulation, which watched this finger too, is to let go of it.
    Keep { finger: u32 },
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
    /// The finger is down on an element it presses unless it scrolls (`slipped`: it moved, so holding it does not
    /// press any more).
    Waiting {
        finger: Contact,
        since: Instant,
        slipped: bool,
    },
    /// The finger is the mouse's pressed button.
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
    /// A finger came down; `claim`: what the element there does with it; `stops`: it only stops a scrolling that runs
    /// on. Says whether it is taken here: a gesture belongs to whoever has its first finger (`first`), so both fingers
    /// of a pinch go the same way.
    pub(crate) fn down(
        &mut self,
        finger: u32,
        position: Point<Pixels>,
        now: Instant,
        first: bool,
        claim: Option<TouchClaim>,
        stops: bool,
    ) -> (bool, Vec<TouchAction>) {
        let mut actions = Vec::new();
        if first {
            // The end of what came before was not heard.
            actions = self.cancel_gesture();
            self.fingers.clear();
            if claim.is_none() {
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
            self.gesture = match claim {
                _ if stops => Gesture::None,
                Some(TouchClaim::Press) => {
                    actions.push(self.press(position));
                    Gesture::Dragging(contact)
                }
                Some(TouchClaim::PressOrPan) => Gesture::Waiting {
                    finger: contact,
                    since: now,
                    slipped: false,
                },
                Some(TouchClaim::Drag) | None => Gesture::Pressed {
                    finger: contact,
                    since: now,
                },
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

    /// The left button goes down at `position`, a single click.
    fn press(&mut self, position: Point<Pixels>) -> TouchAction {
        self.last_tap = None;
        TouchAction::Down {
            button: MouseButton::Left,
            position,
            tap: None,
        }
    }

    /// Presses with a finger that rested long enough ([`HOLD`]).
    pub(crate) fn held(&mut self, now: Instant) -> Vec<TouchAction> {
        let Gesture::Waiting {
            finger,
            since,
            slipped: false,
        } = self.gesture
        else {
            return Vec::new();
        };
        // The timer may come a little early.
        if now.saturating_duration_since(since) + Duration::from_millis(20) < HOLD {
            return Vec::new();
        }
        self.gesture = Gesture::Dragging(finger);
        // Pressed first: should letting go take the finger away, the release follows the press.
        vec![
            self.press(finger.position),
            TouchAction::Keep { finger: finger.id },
        ]
    }

    /// A finger moved. `None`: not one taken here.
    pub(crate) fn moved(
        &mut self,
        finger: u32,
        position: Point<Pixels>,
        now: Instant,
    ) -> Option<Vec<TouchAction>> {
        if !self.fingers.contains(&finger) {
            return None;
        }
        let mut actions = Vec::new();
        if let Gesture::Waiting {
            finger: waiting,
            slipped,
            ..
        } = &mut self.gesture
            && waiting.id == finger
        {
            let distance = (position - waiting.position).magnitude();
            if distance > TAP_SLIP {
                self.gesture = Gesture::None;
            } else {
                *slipped |= distance > SLOP;
                // Windows' timers wait for the messages before them.
                actions = self.held(now);
            }
            return Some(actions);
        }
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
        let mut actions = self.moved(finger, position, now)?;
        self.fingers.retain(|other| *other != finger);
        match self.gesture {
            Gesture::Waiting {
                finger: waiting, ..
            } if waiting.id == finger => {
                self.gesture = Gesture::None;
                let position = waiting.position;
                actions.extend([
                    self.press(position),
                    TouchAction::Up {
                        button: MouseButton::Left,
                        position,
                    },
                ]);
            }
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
            Gesture::Pressed {
                finger: contact, ..
            }
            | Gesture::Waiting {
                finger: contact, ..
            }
            | Gesture::Dragging(contact) => contact.id == finger,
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
            Gesture::None | Gesture::Pressed { .. } | Gesture::Waiting { .. } => Vec::new(),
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
    const DRAG: Option<TouchClaim> = Some(TouchClaim::Drag);
    const PRESS: Option<TouchClaim> = Some(TouchClaim::Press);
    const PRESS_OR_PAN: Option<TouchClaim> = Some(TouchClaim::PressOrPan);

    #[test]
    fn a_finger_drags_from_where_it_came_down() {
        let now = Instant::now();
        let mut touches = Touches::default();
        assert_eq!(touches.down(1, at(10.0, 10.0), now, true, DRAG, false), (true, vec![]));
        assert_eq!(touches.moved(1, at(14.0, 10.0), now), Some(vec![]), "still a tap");
        assert!(!touches.is_dragging());
        let far = at(30.0, 10.0);
        assert_eq!(
            touches.moved(1, far, now),
            Some(vec![down(LEFT, at(10.0, 10.0), None), moved(far, true)])
        );
        assert!(touches.is_dragging());
        assert_eq!(touches.moved(1, far, now), Some(vec![]), "not moved");
        let end = at(40.0, 12.0);
        assert_eq!(
            touches.up(1, end, now),
            Some(vec![moved(end, true), moved(end, true), up(LEFT, end)])
        );
        assert!(!touches.is_dragging());
        assert_eq!(touches.moved(1, far, now), None, "lifted");
    }

    #[test]
    fn a_tap_is_a_click_and_a_long_press_a_right_click() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let (here, near) = (at(10.0, 10.0), at(22.0, 10.0));
        touches.down(1, here, now, true, DRAG, false);
        assert_eq!(
            touches.up(1, at(12.0, 10.0), now),
            Some(vec![down(LEFT, here, Some(here)), up(LEFT, here)])
        );
        // A second tap near it counts at the first one's place.
        touches.down(2, near, now, true, DRAG, false);
        assert_eq!(
            touches.up(2, near, now),
            Some(vec![down(LEFT, near, Some(here)), up(LEFT, near)])
        );
        touches.down(3, near, now, true, DRAG, false);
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
        assert_eq!(touches.down(1, at(0.0, 0.0), now, true, None, false), (false, vec![]));
        // Its second finger too, wherever it lands.
        assert_eq!(touches.down(2, at(50.0, 0.0), now, false, DRAG, false), (false, vec![]));
        assert_eq!(touches.moved(2, at(60.0, 0.0), now), None);
        assert_eq!(touches.up(2, at(60.0, 0.0), now), None);
        assert_eq!(touches.cancelled(1), None);
    }

    #[test]
    fn a_second_finger_makes_it_a_pinch() {
        let now = Instant::now();
        let mut touches = Touches::default();
        touches.down(1, at(0.0, 0.0), now, true, DRAG, false);
        let center = at(50.0, 0.0);
        assert_eq!(
            touches.down(2, at(100.0, 0.0), now, false, None, false),
            (true, vec![pinch(center, 0.0, TouchPhase::Started)])
        );
        assert_eq!(
            touches.moved(2, at(150.0, 0.0), now),
            Some(vec![pinch(center, 0.5, TouchPhase::Moved)])
        );
        assert_eq!(
            touches.moved(1, at(75.0, 0.0), now),
            Some(vec![pinch(center, -0.5, TouchPhase::Moved)])
        );
        assert_eq!(
            touches.up(1, at(75.0, 0.0), now),
            Some(vec![pinch(center, 0.0, TouchPhase::Ended)])
        );
        // The finger left over does nothing more, nor one that joins it.
        assert_eq!(touches.moved(2, at(0.0, 90.0), now), Some(vec![]));
        assert_eq!(touches.down(3, at(0.0, 0.0), now, false, DRAG, false), (true, vec![]));
        assert_eq!(touches.up(3, at(0.0, 0.0), now), Some(vec![]));
        assert_eq!(touches.up(2, at(0.0, 90.0), now), Some(vec![]));
        assert_eq!(touches.down(4, at(0.0, 0.0), now, false, DRAG, false), (false, vec![]));
    }

    #[test]
    fn a_second_finger_leaves_a_drag_alone() {
        let now = Instant::now();
        let mut touches = Touches::default();
        touches.down(1, at(0.0, 0.0), now, true, DRAG, false);
        touches.moved(1, at(20.0, 0.0), now);
        assert_eq!(touches.down(2, at(100.0, 0.0), now, false, None, false), (true, vec![]));
        assert_eq!(touches.moved(2, at(150.0, 0.0), now), Some(vec![]));
        assert_eq!(touches.cancelled(2), Some(vec![]));
        assert_eq!(
            touches.moved(1, at(30.0, 0.0), now),
            Some(vec![moved(at(30.0, 0.0), true)])
        );
    }

    #[test]
    fn a_finger_taken_away_drops_nothing() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let end = at(20.0, 0.0);
        let cancelled = vec![moved(end, false), up(LEFT, end)];
        touches.down(1, at(0.0, 0.0), now, true, DRAG, false);
        touches.moved(1, end, now);
        assert_eq!(touches.cancelled(1), Some(cancelled.clone()));
        assert_eq!(touches.up(1, end, now), None);
        // Nor does one whose end was not heard when the next comes down.
        touches.down(2, at(0.0, 0.0), now, true, DRAG, false);
        touches.moved(2, end, now);
        assert_eq!(touches.down(3, at(0.0, 0.0), now, true, None, false), (false, cancelled));
        assert!(!touches.is_dragging());
        // A finger that had not moved yet has done nothing.
        touches.down(4, at(0.0, 0.0), now, true, DRAG, false);
        assert_eq!(touches.cancelled(4), Some(vec![]));
    }

    #[test]
    fn a_finger_presses_at_once_and_holds() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let here = at(10.0, 10.0);
        assert_eq!(
            touches.down(1, here, now, true, PRESS, false),
            (true, vec![down(LEFT, here, None)])
        );
        assert_eq!(touches.held(now + HOLD), vec![], "pressed already");
        // However long, it is no right click.
        assert_eq!(
            touches.up(1, here, now + LONG_PRESS * 2),
            Some(vec![moved(here, true), up(LEFT, here)])
        );
        touches.down(2, here, now, true, PRESS, false);
        assert_eq!(
            touches.cancelled(2),
            Some(vec![moved(here, false), up(LEFT, here)]),
            "released when taken away"
        );
    }

    #[test]
    fn a_finger_presses_or_scrolls() {
        let now = Instant::now();
        let mut touches = Touches::default();
        let (here, near) = (at(10.0, 10.0), at(13.0, 10.0));
        let tap = vec![down(LEFT, here, None), up(LEFT, here)];
        let down_here = |touches: &mut Touches, finger| {
            let taken = touches.down(finger, here, now, true, PRESS_OR_PAN, false);
            assert_eq!(taken, (true, vec![]), "it may still scroll");
        };
        // Lifted before: a short press, also when it slipped a little.
        down_here(&mut touches, 1);
        assert_eq!(touches.up(1, near, now), Some(tap.clone()));
        down_here(&mut touches, 2);
        assert_eq!(touches.moved(2, at(22.0, 10.0), now), Some(vec![]));
        assert_eq!(touches.held(now + HOLD), vec![], "it moves");
        assert_eq!(touches.up(2, at(22.0, 10.0), now), Some(tap));
        // Held: pressed until it lifts, by the timer or by a message before it.
        let pressed = vec![down(LEFT, here, None), TouchAction::Keep { finger: 3 }];
        down_here(&mut touches, 3);
        assert_eq!(touches.held(now), vec![], "another finger's timer");
        assert_eq!(touches.held(now + HOLD), pressed);
        assert!(touches.is_dragging());
        assert_eq!(touches.held(now + HOLD), vec![], "once");
        assert_eq!(
            touches.up(3, here, now + LONG_PRESS),
            Some(vec![moved(here, true), up(LEFT, here)])
        );
        down_here(&mut touches, 3);
        assert_eq!(touches.moved(3, near, now + HOLD), Some(pressed));
        touches.up(3, near, now);
        // Scrolling: nothing is pressed, whether the system takes it away or it only moved far.
        down_here(&mut touches, 4);
        assert_eq!(touches.cancelled(4), Some(vec![]));
        assert_eq!(touches.held(now + HOLD), vec![]);
        down_here(&mut touches, 5);
        assert_eq!(touches.moved(5, at(10.0, 60.0), now), Some(vec![]));
        assert_eq!(touches.up(5, here, now + HOLD), Some(vec![]));
        // Nor by one that stops what still scrolls.
        let stopped = touches.down(6, here, now, true, PRESS_OR_PAN, true);
        assert_eq!(stopped, (true, vec![]));
        assert_eq!(touches.held(now + HOLD), vec![]);
        assert_eq!(touches.up(6, here, now + HOLD), Some(vec![]));
    }
}
