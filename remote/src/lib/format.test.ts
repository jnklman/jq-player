import { describe, expect, it } from 'vitest';

import { fmtRunning, fmtTime, meterPercent, nearEnd, numberRuns } from './format';

describe('fmtTime', () => {
  it('turns over to the next minute instead of printing 60', () => {
    expect(fmtTime(119.7)).toBe('2:00');
    expect(fmtTime(59.96)).toBe('1:00');
    expect(fmtTime(59.94)).toBe('59.9 s');
    expect(fmtTime(59.5)).toBe('59.5 s');
    expect(fmtTime(60)).toBe('1:00');
    expect(fmtTime(60.4)).toBe('1:00');
    expect(fmtTime(3599.6)).toBe('60:00');
  });

  it('shows plain values and the unset ones', () => {
    expect(fmtTime(0)).toBe('0.0 s');
    expect(fmtTime(-3)).toBe('0.0 s');
    expect(fmtTime(65)).toBe('1:05');
    expect(fmtTime(null)).toBe('∞');
  });
});

describe('fmtRunning', () => {
  it('ticks the elapsed time with the remaining time', () => {
    expect(fmtRunning(1.04, 8.96)).toEqual(['1.0 s', '9.0 s']);
    expect(fmtRunning(1.06, 8.94)).toEqual(['1.0 s', '9.0 s']);
    expect(fmtRunning(1.0, 9.0)).toEqual(['1.0 s', '9.0 s']);
    // At most one step ahead, so both turn over together.
    expect(fmtRunning(61.5, 30)).toEqual(['1:02', '30.0 s']);
  });

  it('counts up without a known end', () => {
    expect(fmtRunning(3.27, null)).toEqual(['3.2 s', '∞']);
    expect(fmtRunning(3.27, Infinity)).toEqual(['3.2 s', '∞']);
  });
});

describe('other formats', () => {
  it('warns near the end only with a warning time', () => {
    expect(nearEnd(5, 10)).toBe(true);
    expect(nearEnd(11, 10)).toBe(false);
    expect(nearEnd(5, 0)).toBe(false);
    expect(nearEnd(null, 10)).toBe(false);
  });

  it('maps a level onto a meter between the limits', () => {
    const limits = { max_db: 0, min_db: -60 };
    expect(meterPercent(-30, limits)).toBe(50);
    expect(meterPercent(6, limits)).toBe(100);
    expect(meterPercent(-80, limits)).toBe(0);
    expect(meterPercent(null, limits)).toBe(0);
  });

  it('finds the numbers in a text with their signs and separators', () => {
    const numbers = (text: string) => numberRuns(text).flatMap((run) => (run.number ? [run.text] : []));
    expect(numbers('Folgt in 4,0 s')).toEqual(['4,0']);
    expect(numbers('Vamp 1 · 4/∞')).toEqual(['1', '4/∞']);
    expect(numbers('80 % · +3 st')).toEqual(['80', '+3']);
    expect(numbers('Fading out')).toEqual([]);
    expect(
      numberRuns('Loop 2/3 ok')
        .map((run) => run.text)
        .join(''),
    ).toBe('Loop 2/3 ok');
  });
});
