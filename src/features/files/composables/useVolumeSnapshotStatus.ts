
import { tr } from '../../../composables/useLocale';
import { computed, type Ref } from 'vue';
import { useCaseSnapshots } from '../../cases/api';
import { unreadableDirectoryLines } from '../../../lib/models/unreadableDirectories';
import { volumeKeyOfNode } from '../../../lib/models/volumeNames';
import type { ImageId } from '../../../lib/ipc/ids';

interface StackFrame {
  id: string;
}

export interface SnapshotStatus {
  /** `partial`: the index lacks directories that could not be read. */
  state: 'building' | 'ready' | 'partial' | 'stale';
  label: string;
  /** Those directories, one a line. */
  unreadable?: string;
}

/** The key of the index that holds node `id`: its volume's (every partition, logical volume and APFS
 *  volume has an index of its own), else `root` for a folder, an archive or another logical source. */
export function volumeKeyOfId(id: string): string {
  return volumeKeyOfNode(id) ?? 'root';
}

export function useVolumeSnapshotStatus(options: {
  imageId: () => ImageId;
  stack: Ref<StackFrame[]>;
}) {
  const { activeCase, snapshots, buildProgress } = useCaseSnapshots();

  // Volume roots key by their own volume key; docker / folder evidence keys by
  // `root`. Flat mode can jump from root to a deep fs node, so derive from id
  // shape instead of relying on stack prefixes.
  const volumeKey = computed<string | null>(() => {
    const frame = options.stack.value[1];
    if (!frame) return null;
    return volumeKeyOfId(frame.id);
  });

  const snapshotStatus = computed<SnapshotStatus | null>(() => {
    const key = volumeKey.value;
    if (!key) return null;
    const imageId = options.imageId();
    const building = buildProgress.value.get(`${imageId}:${key}`);
    if (
      building &&
      (building.phase === 'walking' || building.phase === 'started' || building.phase === 'indexing')
    ) {
      return { state: 'building', get label() { return tr("快照构建中 · {0} 条", { 0: building.entries.toLocaleString() }); } };
    }
    const snap = snapshots.value.find(s => s.image_id === imageId && s.volume_key === key);
    if (!snap) return null;
    if (snap.stale) return { state: 'stale', get label() { return tr("快照已过期"); } };
    const count = snap.entry_count.toLocaleString();
    const label = snap.truncated ? tr("快照就绪 · {0} 条（截断）", { 0: count }) : tr("快照就绪 · {0} 条", { 0: count });
    if (!snap.unreadable) return { state: 'ready', label };
    return {
      state: 'partial',
      label: `${label}${tr("，{0} 个目录读不出", { 0: snap.unreadable.count.toLocaleString() })}`,
      unreadable: unreadableDirectoryLines(snap.unreadable, tr),
    };
  });

  return {
    activeCase,
    volumeKey,
    snapshotStatus,
  };
}
