import { onScopeDispose, ref, shallowRef, watch } from 'vue';
import { fsChildren } from '../../../lib/ipc/fs/query';
import type { ImageId } from '../../../lib/ipc/ids';

/** A volume a search can be limited to: a partition of the evidence. */
export interface SearchVolume {
  key: string;
  name: string;
  size: number;
}

/** The partitions of the evidence, read once when first needed and again for another evidence. */
export function useSearchVolumes(options: { imageId: () => ImageId }) {
  const volumes = shallowRef<SearchVolume[]>([]);
  const loading = ref(false);
  const failed = ref('');
  let loaded = false;
  let generation = 0;
  let disposed = false;

  async function ensure() {
    if (loaded || loading.value || disposed) return;
    const captured = ++generation;
    const imageId = options.imageId();
    loading.value = true;
    failed.value = '';
    try {
      const children = await fsChildren({ imageId, parentId: 'root' });
      if (disposed || captured !== generation) return;
      volumes.value = children
        .filter(node => node.id.startsWith('part:'))
        .map(node => ({ key: node.id, name: node.name, size: node.size }));
      loaded = true;
    } catch (error) {
      if (!disposed && captured === generation) failed.value = String(error);
    } finally {
      if (!disposed && captured === generation) loading.value = false;
    }
  }

  /** How a condition chip names a volume: its name, else its key. */
  function labelOf(key: string): string {
    return volumes.value.find(volume => volume.key === key)?.name || key;
  }

  watch(options.imageId, () => {
    generation += 1;
    loaded = false;
    loading.value = false;
    failed.value = '';
    volumes.value = [];
  }, { flush: 'sync' });
  onScopeDispose(() => { disposed = true; generation += 1; });

  return { volumes, loading, failed, ensure, labelOf };
}
