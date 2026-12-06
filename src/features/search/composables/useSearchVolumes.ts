import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue';
import { tr } from '../../../composables/useLocale';
import { fsVolumes } from '../../../lib/ipc/fs/query';
import type { FsVolume } from '../../../lib/ipc/fs/types';
import type { ImageId } from '../../../lib/ipc/ids';
import { volumeKeyLabel, volumeLabel } from '../../../lib/models/volumeNames';

/** A volume a search can be limited to: one with an index of its own. */
export interface SearchVolume {
  key: string;
  name: string;
  size: number;
}

/** The volume table of the evidence, read once when first needed and again for another evidence. */
export function useSearchVolumes(options: { imageId: () => ImageId }) {
  const table = shallowRef<FsVolume[]>([]);
  const loading = ref(false);
  const failed = ref('');
  let loaded = false;
  let generation = 0;
  let disposed = false;

  /** The volumes with an index of their own: partitions with a file system, logical and APFS volumes. */
  const volumes = computed<SearchVolume[]>(() => table.value
    .filter(volume => volume.indexed)
    .map(volume => ({ key: volume.volume_key, name: volumeLabel(volume, tr), size: volume.size })));

  async function ensure() {
    if (loaded || loading.value || disposed) return;
    const captured = ++generation;
    const imageId = options.imageId();
    loading.value = true;
    failed.value = '';
    try {
      const listed = await fsVolumes({ imageId });
      if (disposed || captured !== generation) return;
      table.value = listed;
      loaded = true;
    } catch (error) {
      if (!disposed && captured === generation) failed.value = String(error);
    } finally {
      if (!disposed && captured === generation) loading.value = false;
    }
  }

  /** How a condition chip, a facet or a footer names a volume key: 分区 N with the volume's title. */
  function labelOf(key: string): string {
    return volumeKeyLabel(key, table.value, tr);
  }

  watch(options.imageId, () => {
    generation += 1;
    loaded = false;
    loading.value = false;
    failed.value = '';
    table.value = [];
  }, { flush: 'sync' });
  onScopeDispose(() => { disposed = true; generation += 1; });

  return { volumes, loading, failed, ensure, labelOf };
}
