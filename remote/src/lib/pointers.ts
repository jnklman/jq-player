// Fingers (and the mouse) on buttons that act as they go down and are held, each by itself: `click` comes only once a
// finger lifts, and only for the first one. Where the area around the buttons scrolls, a finger presses once it has
// rested for a moment or lifts; one that moves before scrolls.

/** How long a finger rests before it presses where the area scrolls, in ms (as in the program, `HOLD` in
 * `vendor/gpui_platform_windows/src/touch.rs`). */
export const REST = 150;
/** How far it may slip meanwhile, in px. */
const SLOP = 8;

export interface Point {
  x: number;
  y: number;
}

export interface PointerUse<T> {
  /** The pointer presses `item`. */
  press(item: T, id: number, at: Point): void;
  /** It moved while it presses. */
  move?(item: T, id: number, at: Point): void;
  /** The press is over. `cancelled`: the browser or the page broke it off. */
  end(item: T, id: number, cancelled: boolean): void;
}

interface Down<T> {
  item: T;
  touch: boolean;
  at: Point;
  /** Until it presses. */
  rest: ReturnType<typeof setTimeout> | null;
}

export class Pointers<T> {
  #use: PointerUse<T>;
  #down = new Map<number, Down<T>>();

  constructor(use: PointerUse<T>) {
    this.#use = use;
  }

  /** A pointer came down on `item`; `scrolls`: a finger there may be about to scroll. */
  down(event: PointerEvent, item: T, scrolls: boolean) {
    if (event.button !== 0) return;
    const id = event.pointerId;
    this.#finish(id, true);
    if (this.#down.size === 0) this.#listen();
    const at = { x: event.clientX, y: event.clientY };
    const touch = event.pointerType !== 'mouse';
    const down: Down<T> = { item, touch, at, rest: null };
    this.#down.set(id, down);
    if (touch && scrolls) {
      down.rest = setTimeout(() => this.#press(id, down), REST);
      return;
    }
    this.#press(id, down);
  }

  /** Breaks off every press, e.g. when nothing may tell any more that a finger lifts. */
  endAll() {
    for (const id of [...this.#down.keys()]) this.#finish(id, true);
  }

  /**
   * Keeps the browser from scrolling or zooming with a finger that presses: an attachment for the element around the
   * buttons. Its listeners must be there before the touch begins, and not passive.
   */
  guard = (element: HTMLElement) => {
    const touchMove = (event: TouchEvent) => {
      const presses = [...this.#down.values()].some((down) => down.rest === null);
      if (presses && event.cancelable) event.preventDefault();
    };
    const prevent = (event: Event) => event.preventDefault();
    element.addEventListener('touchmove', touchMove, { passive: false });
    // Safari's pinch; a long press' menu elsewhere, which would end the press.
    element.addEventListener('gesturestart', prevent, { passive: false });
    element.addEventListener('contextmenu', prevent);
    return () => {
      element.removeEventListener('touchmove', touchMove);
      element.removeEventListener('gesturestart', prevent);
      element.removeEventListener('contextmenu', prevent);
      this.endAll();
    };
  };

  #press(id: number, down: Down<T>) {
    if (down.rest !== null) clearTimeout(down.rest);
    down.rest = null;
    try {
      // On an element that stays: a finger belongs to the one it came down on, and were that gone (another page
      // opened meanwhile), some browsers would not tell when it lifts.
      document.documentElement.setPointerCapture(id);
    } catch {
      // It is up already.
    }
    this.#use.press(down.item, id, down.at);
  }

  #finish(id: number, cancelled: boolean) {
    const down = this.#down.get(id);
    if (!down) return;
    // Lifted before it rested long enough: a short press. Broken off before: none, it scrolls.
    if (down.rest !== null && !cancelled) this.#press(id, down);
    this.#down.delete(id);
    if (this.#down.size === 0) this.#unlisten();
    if (down.rest !== null) clearTimeout(down.rest);
    else this.#use.end(down.item, id, cancelled);
  }

  #moved = (event: PointerEvent) => {
    const down = this.#down.get(event.pointerId);
    if (!down) return;
    const at = { x: event.clientX, y: event.clientY };
    if (down.rest === null) this.#use.move?.(down.item, event.pointerId, at);
    else if (Math.hypot(at.x - down.at.x, at.y - down.at.y) > SLOP) this.#finish(event.pointerId, true);
  };
  #up = (event: PointerEvent) => this.#finish(event.pointerId, false);
  #cancelled = (event: PointerEvent) => this.#finish(event.pointerId, true);
  /** The touches as the browser counts them, should a finger's own end have gone missing. */
  #touchEnd = (event: TouchEvent) => {
    if (event.touches.length > 0) return;
    for (const [id, down] of [...this.#down]) if (down.touch) this.#finish(id, true);
  };
  /** Nothing tells any more when a press ends. */
  #away = () => this.endAll();
  #hidden = () => {
    if (document.visibilityState === 'hidden') this.endAll();
  };

  // Capture phase on the window: whatever is under the finger by then.
  #listen() {
    window.addEventListener('pointermove', this.#moved, true);
    window.addEventListener('pointerup', this.#up, true);
    window.addEventListener('pointercancel', this.#cancelled, true);
    window.addEventListener('touchend', this.#touchEnd, true);
    window.addEventListener('touchcancel', this.#touchEnd, true);
    window.addEventListener('blur', this.#away);
    window.addEventListener('pagehide', this.#away);
    document.addEventListener('visibilitychange', this.#hidden);
  }

  #unlisten() {
    window.removeEventListener('pointermove', this.#moved, true);
    window.removeEventListener('pointerup', this.#up, true);
    window.removeEventListener('pointercancel', this.#cancelled, true);
    window.removeEventListener('touchend', this.#touchEnd, true);
    window.removeEventListener('touchcancel', this.#touchEnd, true);
    window.removeEventListener('blur', this.#away);
    window.removeEventListener('pagehide', this.#away);
    document.removeEventListener('visibilitychange', this.#hidden);
  }
}

/** Marks the buttons that take every finger themselves (`Pointers`). */
export const OWN_POINTERS = 'data-own-pointers';

/**
 * Lets every finger tap the page's other buttons: a browser makes a click only of the first finger, so FADE ALL or a
 * page's tab would do nothing while another finger holds a sound. Returns what ends it.
 */
export function tapWithEveryFinger(): () => void {
  const taps = new Map<number, { button: HTMLElement; at: Point }>();
  /** The button clicked for a finger last, and when: a browser that clicks for it as well must not do it twice. */
  let clicked: { button: HTMLElement; at: number } | null = null;

  const buttonAt = (target: EventTarget | null) => {
    const button = target instanceof Element ? target.closest<HTMLElement>('button, [role="button"], a[href]') : null;
    if (!button || button.hasAttribute(OWN_POINTERS)) return null;
    return button.matches(':disabled, [aria-disabled="true"], [data-disabled]') ? null : button;
  };
  const down = (event: PointerEvent) => {
    if (event.pointerType !== 'touch' || event.isPrimary) return;
    const button = buttonAt(event.target);
    if (button) taps.set(event.pointerId, { button, at: { x: event.clientX, y: event.clientY } });
  };
  const up = (event: PointerEvent) => {
    const tap = taps.get(event.pointerId);
    taps.delete(event.pointerId);
    if (!tap || !tap.button.isConnected || buttonAt(tap.button) !== tap.button) return;
    // Slid off it: thought better of, as with a click.
    const box = tap.button.getBoundingClientRect();
    const { clientX: x, clientY: y } = event;
    if (x < box.left || x > box.right || y < box.top || y > box.bottom) return;
    tap.button.click();
    clicked = { button: tap.button, at: event.timeStamp };
  };
  const cancel = (event: PointerEvent) => void taps.delete(event.pointerId);
  const click = (event: MouseEvent) => {
    if (!event.isTrusted || !clicked || event.timeStamp - clicked.at > 500) return;
    if (event.target instanceof Node && clicked.button.contains(event.target)) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  };
  window.addEventListener('pointerdown', down, true);
  window.addEventListener('pointerup', up, true);
  window.addEventListener('pointercancel', cancel, true);
  window.addEventListener('click', click, true);
  return () => {
    window.removeEventListener('pointerdown', down, true);
    window.removeEventListener('pointerup', up, true);
    window.removeEventListener('pointercancel', cancel, true);
    window.removeEventListener('click', click, true);
  };
}

/**
 * For a button that acts as it is pressed, like GO, not when it is let go: `{...onPress(act)}`. A click no pointer made
 * (Space, a screen reader) acts as well. Give the button `touch-none`, or a finger that scrolls there would press it.
 */
export function onPress(act: () => void) {
  return {
    onpointerdown(event: PointerEvent & { currentTarget: HTMLElement }) {
      // (Some browsers tell a disabled button of pointers.)
      if (event.button === 0 && !event.currentTarget.matches(':disabled')) act();
    },
    onclick(event: MouseEvent) {
      if (event.detail === 0) act();
    },
  };
}
