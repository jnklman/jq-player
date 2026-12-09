import { describe, expect, it } from 'vitest';

import { parsePieces, parseRichText, plainText } from './richText';

describe('parseRichText', () => {
  it('reads each marker', () => {
    expect(parseRichText('a **b** *c* __d__ ~~e~~')).toEqual([
      { text: 'a ' },
      { text: 'b', bold: true },
      { text: ' ' },
      { text: 'c', italic: true },
      { text: ' ' },
      { text: 'd', underline: true },
      { text: ' ' },
      { text: 'e', strike: true },
    ]);
  });

  it('nests formats', () => {
    expect(parseRichText('***a***')).toEqual([{ text: 'a', bold: true, italic: true }]);
    expect(parseRichText('*x **y** z*')).toEqual([
      { text: 'x ', italic: true },
      { text: 'y', italic: true, bold: true },
      { text: ' z', italic: true },
    ]);
  });

  it('leaves unpaired markers and markers across lines as text', () => {
    expect(parseRichText('2 * 3 = 6')).toEqual([{ text: '2 * 3 = 6' }]);
    expect(parseRichText('**a\nb**')).toEqual([{ text: '**a' }, { text: '\n' }, { text: 'b**' }]);
    expect(parseRichText('****')).toEqual([{ text: '****' }]);
    expect(parseRichText('datei_name.wav')).toEqual([{ text: 'datei_name.wav' }]);
  });

  it('gives the plain text', () => {
    expect(plainText('**Achtung:** __leise__ einblenden')).toBe('Achtung: leise einblenden');
  });
});

describe('parsePieces', () => {
  it('gives every piece with its place in the text, markers included', () => {
    expect(parsePieces('a\n**b**')).toEqual([
      { text: 'a', from: 0 },
      { text: '\n', from: 1 },
      { text: '**', from: 2, marker: true },
      { text: 'b', from: 4, bold: true },
      { text: '**', from: 5, marker: true },
    ]);
  });
});
