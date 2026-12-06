import { describe, expect, it } from 'vitest';
import { formatDumpOffset, hexDumpRows, parseHexPairs } from './hexDump';

describe('hex dump', () => {
  it('reads hex pairs and refuses anything else', () => {
    expect(parseHexPairs(' 50 4b\n03  04 ')).toEqual([0x50, 0x4b, 0x03, 0x04]);
    expect(parseHexPairs('')).toEqual([]);
    expect(parseHexPairs('50 4G')).toBeNull();
    expect(parseHexPairs('504B')).toBeNull();
  });

  it('lays bytes out in rows aligned to the source offsets, the match marked', () => {
    // Bytes at 0x1E..0x23: the row starting at 0x10 ends with the first two, the next row holds four.
    const rows = hexDumpRows([0x00, 0x41, 0x50, 0x4b, 0x0a, 0x7f], 0x1e, 2, 4);
    expect(rows.map(row => formatDumpOffset(row.offset))).toEqual(['00000010', '00000020']);
    expect(rows[0].cells.slice(0, 14).every(cell => cell === null)).toBe(true);
    expect(rows[0].cells.slice(14)).toEqual([
      { hex: '00', ascii: '.', matched: false },
      { hex: '41', ascii: 'A', matched: false },
    ]);
    expect(rows[1].cells.slice(0, 5)).toEqual([
      { hex: '50', ascii: 'P', matched: true },
      { hex: '4B', ascii: 'K', matched: true },
      { hex: '0A', ascii: '.', matched: false },
      { hex: '7F', ascii: '.', matched: false },
      null,
    ]);
    expect(hexDumpRows([], 0, 0, 0)).toEqual([]);
  });
});
