import { describe, expect, it } from 'vitest';
import { searchInKind, searchInLabel } from './searchIn';

describe('searchInKind', () => {
  it('names volumes, directories and files', () => {
    expect(searchInKind({ id: 'part:2', kind: 'dir' })).toBe('partition');
    expect(searchInKind({ id: 'lvm:2:0', kind: 'dir' })).toBe('partition');
    expect(searchInKind({ id: '1234', kind: 'file' })).toBe('file');
  });

  it('leaves out what the volume indexes do not hold', () => {
    expect(searchInKind({ id: 'unalloc:part:2', kind: 'file' })).toBeNull();
    expect(searchInKind({ id: 'diskgap:0', kind: 'file' })).toBeNull();
    expect(searchInKind({ id: 'host-docker:abc:', kind: 'dir' })).toBeNull();
    expect(searchInKind({ id: '77', kind: 'symlink' })).toBeNull();
  });
});

describe('searchInLabel', () => {
  it('names the one node or counts the checked ones', () => {
    expect(searchInLabel('dir', 1)).toBe('在此目录中搜索');
    expect(searchInLabel('file', 1)).toBe('在此文件中搜索');
    expect(searchInLabel('partition', 1)).toBe('在此分区中搜索');
    expect(searchInLabel(null, 3)).toBe('在勾选的 3 项中搜索');
  });
});
