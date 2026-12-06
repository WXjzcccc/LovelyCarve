import type { SearchCodePage, SearchPattern, SearchProbeMatch } from '../../../lib/ipc/search';
import { CODE_PAGES } from './searchQuery';

/** The longest sample the backend takes, in bytes of UTF-8. */
export const PROBE_SAMPLE_MAX_BYTES = 64 * 1024;

/** A run of the sample, marked when a match covers it. */
export interface ProbeSegment {
  text: string;
  matched: boolean;
}

/** How many matches one pattern of a probe has, and the encodings they were found in. */
export interface ProbePatternCount {
  /** The pattern's place in the list the probe was given. */
  index: number;
  pattern: SearchPattern;
  count: number;
  encodings: SearchCodePage[];
}

/** The sample's length in bytes of UTF-8. */
export function utf8Length(text: string): number {
  let bytes = 0;
  for (const character of text) {
    const point = character.codePointAt(0) ?? 0;
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return bytes;
}

/**
 * The sample cut at the edges of its matches, whose places count code points. Overlapping matches
 * join into one marked run; matches that only touch stay apart.
 */
export function probeSegments(sample: string, matches: readonly SearchProbeMatch[]): ProbeSegment[] {
  if (!matches.length) return [{ text: sample, matched: false }];
  const points = Array.from(sample);
  const clamp = (place: number) => Math.max(0, Math.min(place, points.length));
  const ranges = matches
    .map(match => [clamp(match.start), clamp(match.end)] as [number, number])
    .filter(([start, end]) => end > start)
    .sort((left, right) => left[0] - right[0] || left[1] - right[1]);
  const joined: [number, number][] = [];
  for (const [start, end] of ranges) {
    const last = joined[joined.length - 1];
    if (last && start < last[1]) last[1] = Math.max(last[1], end);
    else joined.push([start, end]);
  }
  const segments: ProbeSegment[] = [];
  let cursor = 0;
  for (const [start, end] of joined) {
    if (start > cursor) segments.push({ text: points.slice(cursor, start).join(''), matched: false });
    segments.push({ text: points.slice(start, end).join(''), matched: true });
    cursor = end;
  }
  if (cursor < points.length) segments.push({ text: points.slice(cursor).join(''), matched: false });
  return segments;
}

/** The patterns with matches, in the order given, with their counts and encodings. */
export function probePatternCounts(patterns: readonly SearchPattern[], matches: readonly SearchProbeMatch[]): ProbePatternCount[] {
  const counts = new Map<number, { count: number; encodings: Set<SearchCodePage> }>();
  for (const match of matches) {
    if (!patterns[match.pattern]) continue;
    const entry = counts.get(match.pattern) ?? { count: 0, encodings: new Set<SearchCodePage>() };
    entry.count += 1;
    for (const encoding of match.encodings) entry.encodings.add(encoding);
    counts.set(match.pattern, entry);
  }
  return [...counts.entries()]
    .sort(([left], [right]) => left - right)
    .map(([index, entry]) => ({
      index,
      pattern: patterns[index],
      count: entry.count,
      encodings: CODE_PAGES.filter(page => entry.encodings.has(page)),
    }));
}
