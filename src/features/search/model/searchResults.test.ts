import { describe, expect, it } from 'vitest';
import type { GlobalSearchHit } from '../../../lib/ipc/search';
import {
  centerSearchContext,
  formatHitOffset,
  formatSearchFileSize,
  highlightSearchPattern,
  hitCellContext,
  hitContextAnchor,
  hitDetailSegments,
  hitMatchText,
  hitParts,
  patternOfHit,
  sourceKindLabel,
} from './searchResults';

const hit: GlobalSearchHit = {
  hit_seq: 3,
  node_id: 'ntfs:part:0:1234',
  volume_key: 'part:0',
  file_path: 'part:0:/Users/Alice/accounts.txt',
  file_name: 'accounts.txt',
  file_size: 2048,
  file_offset: 0x2a1,
  match_len: 8,
  encoding: 'UTF-8',
  pattern: 'password',
  pattern_kind: 'keyword',
  match_count: 2,
  context_preview: 'Password=password',
  context_full: '',
  md5: '',
  sha256: '',
  source_kind: 'file',
};

describe('global search presentation helpers', () => {
  it('formats offsets as uppercase hex with the h suffix', () => {
    expect(formatHitOffset(hit)).toBe('2A1h');
    expect(formatHitOffset({ ...hit, file_offset: 0 })).toBe('0h');
    expect(formatHitOffset({ ...hit, file_offset: 123456789 })).toBe('75BCD15h');
  });

  it('formats file sizes across units', () => {
    expect(formatSearchFileSize(512)).toBe('512 B');
    expect(formatSearchFileSize(2048)).toBe('2.0 KB');
    expect(formatSearchFileSize(5 * 1024 * 1024)).toBe('5.0 MB');
    expect(formatSearchFileSize(3 * 1024 * 1024 * 1024)).toBe('3.0 GB');
  });

  it('labels source kinds', () => {
    expect(sourceKindLabel('file')).toBe('文件');
    expect(sourceKindLabel('unallocated')).toBe('未分配');
    expect(sourceKindLabel('diskgap')).toBe('分区间隙');
  });


  it('anchors a hit where the backend cut its context', () => {
    expect(hitContextAnchor(hit)).toBe(64);
    expect(hitContextAnchor({ ...hit, file_offset: 10 })).toBe(10);
    expect(hitContextAnchor({ ...hit, encoding: 'UTF-16LE' })).toBe(32);
  });

  it('centers the match nearest the hit and keeps the others highlighted', () => {
    const text = `password ${'a'.repeat(54)}PASSWORD tail`;
    expect(centerSearchContext(text, 'password', 64)).toEqual({
      before: [{ text: 'password', matched: true }, { text: ` ${'a'.repeat(54)}`, matched: false }],
      match: 'PASSWORD',
      after: [{ text: ' tail', matched: false }],
    });
    expect(centerSearchContext('short password', 'password', 0)).toEqual({
      before: [{ text: 'short ', matched: false }],
      match: 'password',
      after: [{ text: '', matched: false }],
    });
  });

  it('splits at the hit when the pattern text does not occur', () => {
    expect(centerSearchContext('id=1234;', '\\d{4}', 3)).toEqual({
      before: [{ text: 'id=', matched: false }],
      match: '',
      after: [{ text: '1234;', matched: false }],
    });
  });

  it('cuts the full context where the backend located the match, by code points', () => {
    const located = { ...hit, context_full: '😀 密码=Password1\nnext', match_start: 5, match_chars: 9 };
    expect(hitParts(located)).toEqual({ before: '😀 密码=', match: 'Password1', after: '\nnext' });
    expect(hitParts({ ...located, match_start: 40 })).toBeNull();
    expect(hitParts({ ...located, match_start: undefined })).toBeNull();
    expect(hitCellContext(located)).toEqual({
      before: [{ text: '😀 密码=', matched: false }], match: 'Password1', after: [{ text: ' / next', matched: false }],
    });
    expect(hitDetailSegments(located)).toEqual([
      { text: '😀 密码=', matched: false }, { text: 'Password1', matched: true }, { text: '\nnext', matched: false },
    ]);
    expect(hitMatchText(located)).toBe('Password1');
    // Bytes are not searched as text.
    expect(hitMatchText({ ...located, pattern_kind: 'hex', encoding: '' })).toBeNull();
  });

  it('finds the pattern of a search a hit belongs to', () => {
    const patterns = [{ kind: 'text' as const, text: 'password' }, { kind: 'regex' as const, text: 'password', label: '口令' }];
    expect(patternOfHit(hit, patterns)).toEqual(patterns[0]);
    expect(patternOfHit({ pattern: 'password', pattern_kind: 'regex' }, patterns)?.label).toBe('口令');
    expect(patternOfHit({ pattern: 'other', pattern_kind: 'hex' }, patterns)).toBeUndefined();
  });

  it('highlights every pattern match without changing its original casing', () => {
    expect(highlightSearchPattern('Password=password', 'password')).toEqual([
      { text: 'Password', matched: true },
      { text: '=', matched: false },
      { text: 'password', matched: true },
    ]);
  });
});
