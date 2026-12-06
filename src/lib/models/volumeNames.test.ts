import { describe, expect, it } from 'vitest';
import type { FsVolume } from '../ipc/fs/types';
import {
  isIndexedVolumeRoot,
  rootEntryLabel,
  volumeKeyLabel,
  volumeKeyOfNode,
  volumeLabel,
  volumeNumberOf,
} from './volumeNames';

function volume(extra: Partial<FsVolume>): FsVolume {
  return {
    number: 3, name: 'p3', node_id: 'lvm:2:0', volume_key: 'lvm:2:0', role: 'logical_volume', filesystem: 'ext4',
    size: 1, title: 'ubuntu-lv', container: 2, member_of: null, browsable: true, indexed: true, ...extra,
  };
}

describe('volume names', () => {
  it('read the number of p<N> only', () => {
    expect([volumeNumberOf('p0'), volumeNumberOf('p12'), volumeNumberOf('P3'), volumeNumberOf('p'), volumeNumberOf('pa')])
      .toEqual([0, 12, null, null, null]);
  });
  it('name the entries of the evidence root', () => {
    expect(rootEntryLabel({ id: 'part:0', name: 'p0' })).toBe('分区 0');
    expect(rootEntryLabel({ id: 'lvm:2:0', name: 'p3' })).toBe('分区 3');
    expect(rootEntryLabel({ id: 'diskgap:0x0:0x100000', name: 'gap0' })).toBe('分区间隙 0');
    expect(rootEntryLabel({ id: 'host-docker:', name: 'docker' })).toBe('Docker');
    // The root of a logical source keeps its own name, even one that looks like a volume's.
    expect(rootEntryLabel({ id: 'folder:', name: 'p1' })).toBe('p1');
  });
  it('label volumes by number and title', () => {
    expect(volumeLabel(volume({}))).toBe('分区 3 ubuntu-lv');
    expect(volumeLabel(volume({ title: ' ' }))).toBe('分区 3');
  });
  it('label volume keys through the table, else by their form', () => {
    const table = [volume({})];
    expect(volumeKeyLabel('lvm:2:0', table)).toBe('分区 3 ubuntu-lv');
    expect(volumeKeyLabel('part:1', table)).toBe('分区 1');
    expect(volumeKeyLabel('root', undefined)).toBe('根目录');
    expect(volumeKeyLabel('apfs:part:0:0:', undefined)).toBe('apfs:part:0:0:');
  });
  it('tell indexed volume roots', () => {
    expect(['part:0', 'lvm:1:0', 'apfs:part:0:2:', 'apfs:part:0:0@5:', 'unsupported:1', 'ext4:part:0:12'].map(isIndexedVolumeRoot))
      .toEqual([true, true, true, false, false, false]);
  });
  it('find the volume that holds a node', () => {
    expect([
      'ext4:part:0:12', 'part:0', 'ext4:lvm:1:0:12', 'lvm:1:0', 'unalloc:lvm:1:pe', 'apfs:part:0:2:1234',
      'apfs:part:0:0@5:16', 'diskgap:0x0:0x100000', 'host-docker:',
    ].map(volumeKeyOfNode)).toEqual([
      'part:0', 'part:0', 'lvm:1:0', 'lvm:1:0', 'part:1', 'apfs:part:0:2:', 'apfs:part:0:0@5:', null, null,
    ]);
  });
});
