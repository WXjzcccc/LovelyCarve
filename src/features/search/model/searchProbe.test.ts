import { describe, expect, it } from 'vitest';
import type { SearchPattern, SearchProbeMatch } from '../../../lib/ipc/search';
import { probePatternCounts, probeSegments, utf8Length } from './searchProbe';

const found = (pattern: number, start: number, end: number, encodings: SearchProbeMatch['encodings'] = ['UTF-8']): SearchProbeMatch => ({ pattern, start, end, encodings });

describe('probeSegments', () => {
  it('keeps the sample whole without matches', () => {
    expect(probeSegments('abc', [])).toEqual([{ text: 'abc', matched: false }]);
  });

  it('cuts at code points, past characters outside the basic plane', () => {
    expect(probeSegments('😀电话13812345678号', [found(0, 3, 14)])).toEqual([
      { text: '😀电话', matched: false },
      { text: '13812345678', matched: true },
      { text: '号', matched: false },
    ]);
  });

  it('joins overlapping matches and keeps touching ones apart', () => {
    expect(probeSegments('abcdef', [found(1, 2, 4), found(0, 0, 3), found(0, 4, 5)])).toEqual([
      { text: 'abcd', matched: true },
      { text: 'e', matched: true },
      { text: 'f', matched: false },
    ]);
  });

  it('ignores places beyond the sample', () => {
    expect(probeSegments('ab', [found(0, 1, 9), found(0, 5, 7)])).toEqual([
      { text: 'a', matched: false },
      { text: 'b', matched: true },
    ]);
  });
});

describe('probePatternCounts', () => {
  const patterns: SearchPattern[] = [
    { kind: 'text', text: 'password' },
    { kind: 'regex', text: '1[3-9]\\d{9}', label: '手机号' },
    { kind: 'hex', text: '50 4B' },
  ];

  it('counts the patterns with matches in the order given, encodings in priority order', () => {
    const matches = [found(1, 0, 11, ['UTF-16LE']), found(0, 12, 20, ['GBK', 'ASCII']), found(1, 30, 41, ['ASCII'])];
    expect(probePatternCounts(patterns, matches)).toEqual([
      { index: 0, pattern: patterns[0], count: 1, encodings: ['ASCII', 'GBK'] },
      { index: 1, pattern: patterns[1], count: 2, encodings: ['ASCII', 'UTF-16LE'] },
    ]);
  });

  it('drops matches of places it was not given', () => {
    expect(probePatternCounts(patterns.slice(0, 1), [found(2, 0, 2)])).toEqual([]);
  });
});

describe('utf8Length', () => {
  it('counts bytes of UTF-8', () => {
    expect(utf8Length('a中😀é')).toBe(1 + 3 + 4 + 2);
  });
});
