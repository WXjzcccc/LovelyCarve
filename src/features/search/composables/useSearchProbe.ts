import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue';
import { globalSearchProbe, type SearchPattern, type SearchProbeResult } from '../../../lib/ipc/search';
import { PROBE_SAMPLE_MAX_BYTES, utf8Length } from '../model/searchProbe';
import { searchOptionsOf, type SearchQuery } from '../model/searchQuery';

/** The sample is matched once typing has paused this long. */
export const PROBE_DELAY_MS = 200;

export interface SearchProbeSource {
  query: SearchQuery;
  /** The patterns a search would run. */
  patterns: () => SearchPattern[];
}

/** A probe's answer, with what it was asked: the matches name patterns by place in `patterns`. */
export interface SearchProbeAnswer {
  sample: string;
  patterns: SearchPattern[];
  result: SearchProbeResult;
}

/**
 * The query bar's sample: while the strip is open, the backend matches it with the query's
 * patterns, encodings and case once typing pauses, using the matchers of the scan.
 */
export function useSearchProbe(source: SearchProbeSource) {
  const open = ref(false);
  const sample = ref('');
  const answer = shallowRef<SearchProbeAnswer | null>(null);
  const failed = ref('');
  const pending = ref(false);
  // A UTF-16 unit takes at most three bytes of UTF-8, so short samples skip the count.
  const tooLong = computed(() => sample.value.length > PROBE_SAMPLE_MAX_BYTES / 3 && utf8Length(sample.value) > PROBE_SAMPLE_MAX_BYTES);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let generation = 0;
  let disposed = false;

  const request = computed(() => {
    if (!open.value || !sample.value || tooLong.value) return null;
    const patterns = source.patterns();
    if (!patterns.length || !source.query.options.codepages.length) return null;
    return { options: searchOptionsOf(source.query, patterns), sample: sample.value, patterns };
  });
  const requestKey = computed(() => {
    const asked = request.value;
    return asked ? JSON.stringify([asked.options.patterns, asked.options.codepages, asked.options.match_case, asked.sample]) : '';
  });

  function cancelPending() {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    generation += 1;
    pending.value = false;
  }

  async function run() {
    const asked = request.value;
    if (!asked || disposed) return;
    const current = ++generation;
    pending.value = true;
    try {
      const result = await globalSearchProbe({ options: asked.options, sample: asked.sample });
      if (disposed || current !== generation) return;
      answer.value = { sample: asked.sample, patterns: asked.patterns, result };
      failed.value = '';
    } catch (error) {
      if (disposed || current !== generation) return;
      answer.value = null;
      failed.value = String(error);
    } finally {
      if (!disposed && current === generation) pending.value = false;
    }
  }

  watch(requestKey, key => {
    cancelPending();
    if (!key) {
      answer.value = null;
      failed.value = '';
      return;
    }
    pending.value = true;
    timer = setTimeout(() => {
      timer = null;
      void run();
    }, PROBE_DELAY_MS);
  }, { immediate: true });

  onScopeDispose(() => {
    disposed = true;
    cancelPending();
  });

  return { open, sample, answer, failed, pending, tooLong };
}
