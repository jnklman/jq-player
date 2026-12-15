import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Pointers, REST, tapWithEveryFinger } from './pointers';

const finger = (type: string, pointerId: number, extra: PointerEventInit = {}) =>
  new PointerEvent(type, { pointerId, pointerType: 'touch', isPrimary: pointerId === 1, bubbles: true, ...extra });

describe('Pointers', () => {
  let log: string[];
  let pointers: Pointers<string>;
  beforeEach(() => {
    vi.useFakeTimers();
    log = [];
    pointers = new Pointers<string>({
      press: (item, id) => log.push(`press ${item} ${id}`),
      end: (item, id, cancelled) => log.push(`${cancelled ? 'cancel' : 'end'} ${item} ${id}`),
    });
  });
  afterEach(() => {
    pointers.endAll();
    vi.useRealTimers();
  });

  it('follows each finger by itself', () => {
    pointers.down(finger('pointerdown', 1), 'a', false);
    pointers.down(finger('pointerdown', 2), 'b', false);
    window.dispatchEvent(finger('pointerup', 1));
    expect(log).toEqual(['press a 1', 'press b 2', 'end a 1']);
    window.dispatchEvent(finger('pointerup', 2));
    expect(log.at(-1)).toBe('end b 2');
  });

  it('presses where the area scrolls once the finger rested, and then holds', () => {
    pointers.down(finger('pointerdown', 1), 'a', true);
    vi.advanceTimersByTime(REST - 1);
    expect(log).toEqual([]);
    vi.advanceTimersByTime(1);
    window.dispatchEvent(finger('pointermove', 1, { clientY: 60 }));
    expect(log).toEqual(['press a 1']);
    window.dispatchEvent(finger('pointerup', 1));
    expect(log).toEqual(['press a 1', 'end a 1']);
  });

  it('scrolls with a finger that moves at once, and takes a short tap for a press', () => {
    pointers.down(finger('pointerdown', 1), 'a', true);
    window.dispatchEvent(finger('pointermove', 1, { clientY: 20 }));
    vi.advanceTimersByTime(REST);
    window.dispatchEvent(finger('pointerup', 1));
    expect(log).toEqual([]);
    pointers.down(finger('pointerdown', 2), 'b', true);
    window.dispatchEvent(finger('pointerup', 2));
    expect(log).toEqual(['press b 2', 'end b 2']);
  });

  it('lets go of everything when nothing tells any more that a finger lifts', () => {
    for (const away of [
      () => window.dispatchEvent(finger('pointercancel', 1)),
      () => window.dispatchEvent(new Event('blur')),
      () => window.dispatchEvent(new Event('pagehide')),
      () => window.dispatchEvent(Object.assign(new Event('touchend'), { touches: [] })),
    ]) {
      log = [];
      pointers.down(finger('pointerdown', 1), 'a', false);
      away();
      expect(log).toEqual(['press a 1', 'cancel a 1']);
    }
  });

  it('keeps the browser from scrolling only with a finger that presses', () => {
    const area = document.createElement('div');
    const end = pointers.guard(area);
    const move = () => {
      const event = new Event('touchmove', { cancelable: true });
      area.dispatchEvent(event);
      return event.defaultPrevented;
    };
    pointers.down(finger('pointerdown', 1), 'a', true);
    expect(move()).toBe(false);
    vi.advanceTimersByTime(REST);
    expect(move()).toBe(true);
    end();
    expect(log.at(-1)).toBe('cancel a 1');
  });

  it('ignores the other mouse buttons', () => {
    pointers.down(finger('pointerdown', 1, { pointerType: 'mouse', button: 2 }), 'a', false);
    expect(log).toEqual([]);
  });
});

describe('tapWithEveryFinger', () => {
  it('clicks for the fingers the browser makes no click of', () => {
    const end = tapWithEveryFinger();
    const button = document.body.appendChild(document.createElement('button'));
    const clicked = vi.fn();
    button.addEventListener('click', clicked);
    const tap = (id: number, lift: PointerEventInit = {}) => {
      button.dispatchEvent(finger('pointerdown', id));
      button.dispatchEvent(finger('pointerup', id, lift));
    };
    tap(1);
    expect(clicked).not.toHaveBeenCalled();
    tap(2);
    expect(clicked).toHaveBeenCalledTimes(1);
    tap(2, { clientX: 500 });
    button.disabled = true;
    tap(2);
    expect(clicked).toHaveBeenCalledTimes(1);
    end();
    button.remove();
  });
});
