import { onScopeDispose, ref, shallowRef, watch } from 'vue';
import type { ImageId } from '../../../lib/ipc/ids';
import { globalSearchFacets, type GlobalSearchFacets } from '../../../lib/ipc/search';

/** While a search runs, its counts are read again at most this often. */
export const FACETS_REFRESH_MS = 1000;

/** The hit counts of the selected search by pattern, source kind, encoding and volume. */
export function useSearchFacets(options: { imageId: () => ImageId; searchId: () => string | null; running: () => boolean }) {
  const facets = shallowRef<GlobalSearchFacets | null>(null);
  const failed = ref('');
  let generation = 0;
  let loadedAt = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  function clearTimer() {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  }

  async function load() {
    const searchId = options.searchId();
    if (!searchId || disposed) return;
    const captured = ++generation;
    loadedAt = Date.now();
    try {
      const counted = await globalSearchFacets({ imageId: options.imageId(), searchId });
      if (disposed || captured !== generation) return;
      facets.value = counted;
      failed.value = '';
    } catch (error) {
      if (!disposed && captured === generation) failed.value = String(error);
    }
  }

  /** Progress arrived: count again once a second has passed since the last read. */
  function refreshSoon() {
    if (disposed || timer !== null || !options.running()) return;
    timer = setTimeout(() => {
      timer = null;
      void load();
    }, Math.max(0, FACETS_REFRESH_MS - (Date.now() - loadedAt)));
  }

  watch([options.imageId, options.searchId], () => {
    generation += 1;
    clearTimer();
    facets.value = null;
    failed.value = '';
    void load();
  }, { immediate: true });
  watch(options.running, (running, previous) => {
    if (previous && !running) {
      clearTimer();
      void load();
    }
  });
  onScopeDispose(() => {
    disposed = true;
    generation += 1;
    clearTimer();
  });

  return { facets, failed, load, refreshSoon };
}
