import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue';
import {
  globalSearchHitsPage,
  type GlobalSearchDistinct,
  type GlobalSearchHit,
  type GlobalSearchHitFilter,
  type GlobalSearchHitSort,
  type GlobalSearchPatternRef,
  type GlobalSearchSortKey,
} from '../../../lib/ipc/search';
import type { ImageId, NodeId } from '../../../lib/ipc/ids';

/** Hits one by one, or one row per file with its first hit. */
export type HitView = 'hits' | 'files';

/** The file a hit view is narrowed to, from the files view. */
export interface HitFileFilter {
  nodeId: NodeId;
  name: string;
}

interface SearchHitsOptions { imageId: () => ImageId; searchId: () => string | null; running: () => boolean; }

/** One owner for the selected search's completed pages, its running cursor, view, filters and order. */
export function useSearchHits(options: SearchHitsOptions) {
  const hits = shallowRef<GlobalSearchHit[]>([]);
  const hitsTotal = ref(0);
  const loadingHits = ref(false);
  const hitsError = ref('');
  let failedRead: 'first' | 'more' | 'incremental' | null = null;
  const selectedHitSeq = ref<number | null>(null);
  const selectedHit = computed(() => hits.value.find(hit => hit.hit_seq === selectedHitSeq.value) ?? null);
  const filterKeywordDraft = ref('');
  const filterKeyword = ref('');
  const view = ref<HitView>('hits');
  /** The files view joins files of the same content (MD5). */
  const mergeSame = ref(false);
  const patternFilter = shallowRef<GlobalSearchPatternRef[]>([]);
  const fileFilter = shallowRef<HitFileFilter | null>(null);
  const sourceKindFilter = shallowRef<string[]>([]);
  const encodingFilter = shallowRef<string[]>([]);
  const volumeFilter = shallowRef<string[]>([]);
  const sort = shallowRef<GlobalSearchHitSort>({});
  const distinctMode = computed<GlobalSearchDistinct>(() => (view.value === 'hits' ? 'none' : mergeSame.value ? 'md5' : 'file'));
  const hitFilter = computed<GlobalSearchHitFilter>(() => ({
    patterns: patternFilter.value,
    nodes: view.value === 'hits' && fileFilter.value ? [fileFilter.value.nodeId] : [],
    source_kinds: sourceKindFilter.value,
    encodings: encodingFilter.value,
    volumes: volumeFilter.value,
  }));
  /** Whether anything narrows the hits beyond the view. */
  const narrowed = computed(() => Boolean(
    filterKeyword.value || patternFilter.value.length || (view.value === 'hits' && fileFilter.value)
    || sourceKindFilter.value.length || encodingFilter.value.length || volumeFilter.value.length,
  ));
  let generation = 0;
  let lastLoadedSeq = -1;
  let fetchingGeneration: number | null = null;
  let disposed = false;
  const current = (captured: number) => !disposed && captured === generation;

  /** What a finished search's pages are asked with. */
  const pageArgs = () => ({
    keyword: filterKeyword.value || undefined,
    distinct: distinctMode.value,
    filter: hitFilter.value,
    sort: sort.value.key ? sort.value : undefined,
  });

  async function pollIncremental() {
    const searchId = options.searchId();
    if (!searchId || !options.running() || disposed || fetchingGeneration === generation) return;
    const captured = generation;
    fetchingGeneration = captured;
    hitsError.value = ''; failedRead = null;
    try {
      const page = await globalSearchHitsPage({
        imageId: options.imageId(), searchId, limit: 500,
        afterSeq: lastLoadedSeq >= 0 ? lastLoadedSeq : undefined
      });
      if (!current(captured)) return;
      if (page.items.length) {
        hits.value = hits.value.concat(page.items);
        lastLoadedSeq = page.items[page.items.length - 1].hit_seq;
      }
      // afterSeq total counts only the remaining cursor range.
      hitsTotal.value = hits.value.length;
    } catch (error) { if (current(captured)) { hitsError.value = String(error); failedRead = 'incremental'; } }
    finally { if (fetchingGeneration === captured) fetchingGeneration = null; }
  }
  /** Reload from the first page. `keepSelection` keeps the selected hit when the new page still holds it. */
  async function loadHitsFirstPage(keepSelection = false) {
    if (disposed) return;
    const captured = ++generation;
    const kept = keepSelection ? selectedHitSeq.value : null;
    lastLoadedSeq = -1;
    hits.value = []; hitsTotal.value = 0; selectedHitSeq.value = null;
    hitsError.value = ''; failedRead = null;
    const searchId = options.searchId();
    loadingHits.value = Boolean(searchId);
    if (!searchId) return;
    try {
      if (options.running()) await pollIncremental();
      else {
        const page = await globalSearchHitsPage({ imageId: options.imageId(), searchId, skip: 0, limit: 200, ...pageArgs() });
        if (!current(captured)) return;
        hits.value = page.items; hitsTotal.value = page.total;
        lastLoadedSeq = page.items.length ? page.items[page.items.length - 1].hit_seq : -1;
        if (kept !== null && page.items.some(hit => hit.hit_seq === kept)) selectedHitSeq.value = kept;
      }
    } catch (error) { if (current(captured)) { hitsError.value = String(error); failedRead = 'first'; } }
    finally { if (current(captured)) loadingHits.value = false; }
  }
  async function ensureHitsThrough(index: number) {
    const searchId = options.searchId();
    if (!searchId || disposed || options.running() || loadingHits.value || fetchingGeneration === generation
      || hits.value.length >= hitsTotal.value || index + 60 < hits.value.length) return;
    const captured = generation;
    fetchingGeneration = captured;
    hitsError.value = ''; failedRead = null;
    try {
      const page = await globalSearchHitsPage({ imageId: options.imageId(), searchId, skip: hits.value.length, limit: 200, ...pageArgs() });
      if (!current(captured)) return;
      hits.value = hits.value.concat(page.items); hitsTotal.value = page.total;
    } catch (error) { if (current(captured)) { hitsError.value = String(error); failedRead = 'more'; } }
    finally { if (fetchingGeneration === captured) fetchingGeneration = null; }
  }
  function retryHits() {
    switch (failedRead) {
      case 'incremental': void pollIncremental(); break;
      case 'more': void ensureHitsThrough(hits.value.length); break;
      case 'first': void loadHitsFirstPage(); break;
      case null: break;
    }
  }
  function applyFilters() { filterKeyword.value = filterKeywordDraft.value.trim(); void loadHitsFirstPage(); }
  function clearResultFilter() { filterKeywordDraft.value = ''; applyFilters(); }

  /** Shows the hits of `patterns`; with `additive`, toggles one pattern within the shown ones. */
  function showPatterns(patterns: GlobalSearchPatternRef[], additive = false) {
    const same = (left: GlobalSearchPatternRef, right: GlobalSearchPatternRef) => left.pattern === right.pattern && left.pattern_kind === right.pattern_kind;
    if (additive && patterns.length === 1) {
      const [pattern] = patterns;
      const shown = patternFilter.value;
      patternFilter.value = shown.some(item => same(item, pattern)) ? shown.filter(item => !same(item, pattern)) : [...shown, pattern];
    } else {
      patternFilter.value = patterns;
    }
    void loadHitsFirstPage();
  }
  function setView(next: HitView) {
    if (view.value === next) return;
    view.value = next;
    // Sorting by match count belongs to the files view.
    if (next === 'hits' && sort.value.key === 'match_count') sort.value = {};
    if (next === 'files') fileFilter.value = null;
    void loadHitsFirstPage();
  }
  function setMergeSame(merge: boolean) {
    mergeSame.value = merge;
    void loadHitsFirstPage();
  }
  /** From the files view into the hits of one file. */
  function showFile(hit: GlobalSearchHit) {
    fileFilter.value = { nodeId: hit.node_id, name: hit.file_name };
    view.value = 'hits';
    if (sort.value.key === 'match_count') sort.value = {};
    void loadHitsFirstPage();
  }
  function clearFile() {
    fileFilter.value = null;
    void loadHitsFirstPage();
  }
  function setFacetFilter(facet: 'source_kinds' | 'encodings' | 'volumes', values: string[]) {
    if (facet === 'source_kinds') sourceKindFilter.value = values;
    else if (facet === 'encodings') encodingFilter.value = values;
    else volumeFilter.value = values;
    void loadHitsFirstPage();
  }
  /** A header click sorts by its column, a second click descending, a third back to scan order. */
  function toggleSort(key: GlobalSearchSortKey) {
    const now = sort.value;
    sort.value = now.key !== key ? { key, desc: false } : !now.desc ? { key, desc: true } : {};
    void loadHitsFirstPage();
  }
  function resetFilters() {
    filterKeywordDraft.value = ''; filterKeyword.value = '';
    view.value = 'hits'; mergeSame.value = false;
    patternFilter.value = []; fileFilter.value = null;
    sourceKindFilter.value = []; encodingFilter.value = []; volumeFilter.value = [];
    sort.value = {};
  }
  watch([options.imageId, options.searchId], () => {
    resetFilters();
    void loadHitsFirstPage();
  }, { immediate: true, flush: 'sync' });
  watch(options.running, (running, previous) => { if (previous && !running) void loadHitsFirstPage(); });
  onScopeDispose(() => { disposed = true; generation++; fetchingGeneration = null; });
  return {
    hits, hitsTotal, loadingHits, hitsError, retryHits, selectedHitSeq, selectedHit, filterKeywordDraft, filterKeyword,
    view, mergeSame, patternFilter, fileFilter, sourceKindFilter, encodingFilter, volumeFilter, sort, distinctMode,
    hitFilter, narrowed,
    loadHitsFirstPage, pollIncremental, ensureHitsThrough, applyFilters, clearResultFilter,
    showPatterns, setView, setMergeSame, showFile, clearFile, setFacetFilter, toggleSort,
  };
}
