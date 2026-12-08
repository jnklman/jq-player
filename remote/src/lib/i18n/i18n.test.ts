import { describe, expect, it } from 'vitest';

import { detectLocale, labels, localeOf, translate } from './index.svelte';

describe('locale detection', () => {
  it('maps codes to offered languages', () => {
    expect(localeOf('de-AT')).toBe('de');
    expect(localeOf('en_US.UTF-8')).toBe('en');
    expect(localeOf('fr-FR')).toBeNull();
  });

  it('takes the first offered preference and falls back to English', () => {
    expect(detectLocale(['fr-FR', 'de-DE', 'en'])).toBe('de');
    expect(detectLocale(['fr-FR', 'it'])).toBe('en');
    expect(detectLocale([])).toBe('en');
  });
});

describe('translate', () => {
  it('fills in parameters and picks plural forms', () => {
    expect(translate('en', 'status.cues', { count: 1 })).toBe('1 cue');
    expect(translate('en', 'status.cues', { count: 3 })).toBe('3 cues');
    expect(translate('de', 'status.cues', { count: 3 })).toBe('3 Cues');
    expect(translate('de', 'active.fade_cue', { number: '2' })).toBe('Cue 2 ausfaden');
  });

  it('labels follow the language when read', () => {
    const names = labels({ go: 'action.go', toggle: 'action.toggle_pause_all' });
    expect(names.go).toBe('GO');
  });
});
