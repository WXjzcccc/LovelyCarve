// A hit's stored bytes (hex pairs) laid out as a hex dump: an offset column, rows of 16 bytes
// aligned to the source's offsets, and their ASCII.

/** One byte cell of a dump row; `null` pads a row before the first or after the last byte. */
export interface HexDumpCell {
  hex: string;
  ascii: string;
  matched: boolean;
}

export interface HexDumpRow {
  /** Source offset of the row's first column. */
  offset: number;
  cells: (HexDumpCell | null)[];
}

/** The bytes of a hex pair text (`50 4B 03`); `null` if it holds anything else. */
export function parseHexPairs(text: string): number[] | null {
  const words = text.trim().split(/\s+/).filter(Boolean);
  const bytes: number[] = [];
  for (const word of words) {
    if (!/^[0-9a-f]{2}$/i.test(word)) return null;
    bytes.push(Number.parseInt(word, 16));
  }
  return bytes;
}

/**
 * Rows of `width` bytes for `bytes`, whose first byte lies at source offset `start`; bytes
 * `[matchFrom, matchTo)` (indexes into `bytes`) are the match.
 */
export function hexDumpRows(bytes: readonly number[], start: number, matchFrom: number, matchTo: number, width = 16): HexDumpRow[] {
  if (!bytes.length) return [];
  const first = start - (start % width);
  const end = start + bytes.length;
  const rows: HexDumpRow[] = [];
  for (let offset = first; offset < end; offset += width) {
    const cells: (HexDumpCell | null)[] = [];
    for (let column = 0; column < width; column++) {
      const index = offset + column - start;
      const byte = index >= 0 && index < bytes.length ? bytes[index] : null;
      cells.push(byte === null ? null : {
        hex: byte.toString(16).toUpperCase().padStart(2, '0'),
        ascii: byte >= 0x20 && byte < 0x7f ? String.fromCharCode(byte) : '.',
        matched: index >= matchFrom && index < matchTo,
      });
    }
    rows.push({ offset, cells });
  }
  return rows;
}

/** A row's offset as the dump shows it: eight hex digits at least. */
export function formatDumpOffset(offset: number): string {
  return offset.toString(16).toUpperCase().padStart(8, '0');
}
