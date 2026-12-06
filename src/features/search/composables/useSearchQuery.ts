import { computed, onScopeDispose, reactive, ref, shallowReactive, watch } from 'vue';
import { tr } from '../../../composables/useLocale';
import { usePersistedRef } from '../../../composables/usePersistedRef';
import type { ImageId } from '../../../lib/ipc/ids';
import {
  globalSearchCheck,
  type GlobalSearchHistoryEntry,
  type GlobalSearchOptions,
  type SearchPattern,
  type SearchPatternCheck,
  type SearchPatternKind,
} from '../../../lib/ipc/search';
import {
  CODE_PAGES,
  cloneQuery,
  createQuery,
  defaultScope,
  parsePatternLines,
  patternDisplay,
  patternIssueText,
  patternKey,
  queryFieldErrors,
  queryOfRecord,
  restoreOptions,
  sameQuery,
  searchOptionsOf,
  type QueryScope,
  type SearchQuery,
} from '../model/searchQuery';

/** A pattern is checked once typing has paused this long. */
export const CHECK_DELAY_MS = 200;
const OPTIONS_KEY = 'lovelycarve.search.options';

/** What the query bar's main button does. */
export type QueryAction = 'search' | 'rerun' | 'stop';

export interface SearchQueryOptions {
  imageId: () => ImageId;
  /** The search record the results show. */
  selectedTask: () => GlobalSearchHistoryEntry | null;
  /** Whether that search still runs. */
  running: () => boolean;
  onSearch: (options: GlobalSearchOptions) => void;
  onStop: () => void;
}

/**
 * The query bar's draft: the patterns added as chips, the pattern in the input box (which goes
 * back where it was taken from), the scope and the options. Every pattern is checked by the
 * backend once typing pauses; a record selected while the draft has no unsearched changes loads
 * into it.
 */
export function useSearchQuery(options: SearchQueryOptions) {
  const storedOptions = usePersistedRef<unknown>(OPTIONS_KEY, null);
  const query = reactive(createQuery(restoreOptions(storedOptions.value))) as SearchQuery;
  const input = ref('');
  const inputKind = ref<SearchPatternKind>('text');
  /** Where the input's pattern goes back: the place of the chip it was taken from. */
  const editing = ref<number | null>(null);
  /** The preset name of the chip being edited, kept while its text stays. */
  let editingLabel: { text: string; label: string } | null = null;
  /** A chip to flash: the one a duplicate pattern would have repeated. */
  const flashed = ref<number | null>(null);
  /** The query last loaded or searched: the draft has unsearched changes when it differs. */
  let baseline: SearchQuery | null = null;
  /** A scope another page asked for holds the draft until it is searched or a record is loaded. */
  let held = false;
  let disposed = false;

  const inputPattern = computed<SearchPattern | null>(() => {
    const text = input.value.trim();
    if (!text) return null;
    const label = editingLabel && editingLabel.text === text ? editingLabel.label : undefined;
    return label ? { kind: inputKind.value, text, label } : { kind: inputKind.value, text };
  });
  /** Every pattern a search would run, in order: the chips with the input's pattern in its place. */
  const searchPatterns = computed<SearchPattern[]>(() => {
    const list = [...query.patterns];
    const pattern = inputPattern.value;
    if (pattern) list.splice(Math.min(editing.value ?? list.length, list.length), 0, pattern);
    return list;
  });

  // ── Checks ──
  // Checks are kept by pattern and by what they depend on besides it (encodings, case), so a chip
  // keeps its result while the input changes.
  const checks = shallowReactive(new Map<string, SearchPatternCheck>());
  const checkFailed = ref('');
  const checkContext = computed(() => JSON.stringify([CODE_PAGES.filter(page => query.options.codepages.includes(page)), query.options.matchCase]));
  const checkKey = (pattern: Pick<SearchPattern, 'kind' | 'text'>) => `${checkContext.value}\u0001${pattern.kind}\u0000${pattern.text.trim()}`;
  const checkOf = (pattern: Pick<SearchPattern, 'kind' | 'text'>) => checks.get(checkKey(pattern)) ?? null;
  let checkTimer: ReturnType<typeof setTimeout> | null = null;
  let checkGeneration = 0;
  let pendingCheck: Promise<void> | null = null;

  const unchecked = computed(() => searchPatterns.value.filter(pattern => !checks.has(checkKey(pattern))));

  async function runChecks(): Promise<void> {
    const patterns = unchecked.value;
    if (!patterns.length || disposed || query.options.codepages.length === 0) return;
    const generation = ++checkGeneration;
    const context = checkContext.value;
    const asked = searchOptionsOf(query, patterns);
    try {
      const results = await globalSearchCheck({ options: asked });
      if (disposed || generation !== checkGeneration) return;
      checkFailed.value = '';
      results.forEach((result, index) => {
        const pattern = patterns[index];
        if (pattern) checks.set(`${context}\u0001${pattern.kind}\u0000${pattern.text.trim()}`, result);
      });
    } catch (error) {
      if (!disposed && generation === checkGeneration) checkFailed.value = String(error);
    }
  }

  function scheduleCheck() {
    if (checkTimer !== null) clearTimeout(checkTimer);
    checkTimer = setTimeout(() => {
      checkTimer = null;
      pendingCheck = runChecks().finally(() => { pendingCheck = null; });
    }, CHECK_DELAY_MS);
  }

  /** Runs the checks still due now, for a search that cannot wait for the pause. */
  async function flushChecks(): Promise<void> {
    if (checkTimer !== null) {
      clearTimeout(checkTimer);
      checkTimer = null;
    }
    if (pendingCheck) await pendingCheck;
    if (unchecked.value.length) await runChecks();
  }

  watch(() => unchecked.value.map(pattern => checkKey(pattern)).join('\u0002'), key => { if (key) scheduleCheck(); }, { immediate: true });

  const inputCheck = computed(() => (inputPattern.value ? checkOf(inputPattern.value) : null));
  const chipChecks = computed(() => query.patterns.map(pattern => checkOf(pattern)));
  /** What is wrong with the first pattern that fails its check, naming a chip by its display. */
  const patternError = computed(() => {
    const own = inputCheck.value;
    if (own && !own.valid && own.issue) return { at: 'input' as const, index: -1, text: patternIssueText(own.issue, tr) };
    for (const [index, check] of chipChecks.value.entries()) {
      if (check && !check.valid && check.issue) {
        const pattern = query.patterns[index];
        return { at: 'chip' as const, index, text: tr('{0}：{1}', { 0: patternDisplay(pattern), 1: patternIssueText(check.issue, tr) }) };
      }
    }
    return null;
  });
  const fieldErrors = computed(() => queryFieldErrors(query, tr));
  const fieldError = computed(() => Object.values(fieldErrors.value).find(Boolean) ?? null);
  /** Why a search cannot start, for the disabled button's tooltip. */
  const blockedReason = computed(() => {
    if (!searchPatterns.value.length) return tr('至少需要一个模式');
    return patternError.value?.text ?? fieldError.value ?? null;
  });
  /** The input reads as hex bytes but is typed as text. */
  const suggestsHex = computed(() => inputKind.value === 'text' && inputCheck.value?.suggestion === 'hex');

  // ── The main button ──
  const recordQuery = computed(() => {
    const task = options.selectedTask();
    return task ? queryOfRecord(task) : null;
  });
  const matchesRecord = computed(() => recordQuery.value !== null && sameQuery(query, recordQuery.value, searchPatterns.value));
  const action = computed<QueryAction>(() => (!matchesRecord.value ? 'search' : options.running() ? 'stop' : 'rerun'));

  // ── Editing the patterns ──
  function flash(index: number) {
    flashed.value = null;
    // A new value restarts the chip's animation when the same chip flashes twice.
    queueMicrotask(() => { if (!disposed) flashed.value = index; });
  }

  /** The text a pattern is kept as: its normalized form once its check passed. */
  function keptPattern(pattern: SearchPattern): SearchPattern {
    const check = checkOf(pattern);
    const text = check?.valid ? check.normalized : pattern.text.trim();
    return pattern.label ? { kind: pattern.kind, text, label: pattern.label } : { kind: pattern.kind, text };
  }

  /** Adds a pattern as a chip at `at` (the end by default), unless an equal one is there. */
  function addPattern(pattern: SearchPattern, at = query.patterns.length): boolean {
    const kept = keptPattern(pattern);
    const key = patternKey(kept);
    const existing = query.patterns.findIndex(chip => patternKey(chip) === key);
    if (existing >= 0) {
      flash(existing);
      return false;
    }
    query.patterns.splice(Math.min(at, query.patterns.length), 0, kept);
    return true;
  }

  /** Shift+Enter: the input's pattern becomes a chip, back where it was taken from. */
  function commitInput() {
    const pattern = inputPattern.value;
    if (pattern) addPattern(pattern, editing.value ?? query.patterns.length);
    input.value = '';
    editing.value = null;
    editingLabel = null;
  }

  /** Moves a chip into the input to edit it; a pattern already in the input becomes a chip first. */
  function editChip(index: number) {
    const target = query.patterns[index];
    if (!target) return;
    if (inputPattern.value) commitInput();
    const at = query.patterns.indexOf(target);
    if (at < 0) return;
    query.patterns.splice(at, 1);
    input.value = target.text;
    inputKind.value = target.kind;
    editing.value = at;
    editingLabel = target.label ? { text: target.text, label: target.label } : null;
  }

  function removeChip(index: number) {
    if (index < 0 || index >= query.patterns.length) return;
    query.patterns.splice(index, 1);
    if (editing.value !== null && editing.value > index) editing.value -= 1;
  }

  function clearChips() {
    query.patterns.splice(0, query.patterns.length);
    editing.value = null;
  }

  /** The chips become `patterns`, as when a preset is taken off. */
  function replacePatterns(patterns: SearchPattern[]) {
    query.patterns.splice(0, query.patterns.length, ...patterns);
    editing.value = null;
  }

  /** Backspace in an empty input takes the last chip back to edit it. */
  function editLastChip(): boolean {
    if (input.value || !query.patterns.length) return false;
    editChip(query.patterns.length - 1);
    return true;
  }

  /**
   * Pasted text with line breaks becomes one chip per line (see `parsePatternLines`); returns
   * whether the paste was taken.
   */
  function pasteLines(text: string): boolean {
    if (!/[\r\n]/.test(text.trim())) return false;
    if (inputPattern.value) commitInput();
    for (const pattern of parsePatternLines(text, inputKind.value)) addPattern(pattern);
    return true;
  }

  /** The kind the input's pattern is typed as; the next pattern keeps it. */
  function toggleKind(kind: Exclude<SearchPatternKind, 'text'>) {
    inputKind.value = inputKind.value === kind ? 'text' : kind;
  }

  /** On leaving the input, a hex pattern is shown the one way the search runs it. */
  function normalizeInput() {
    const check = inputCheck.value;
    if (inputKind.value === 'hex' && check?.valid && check.normalized !== input.value.trim()) input.value = check.normalized;
  }

  // ── Searching ──
  async function submit() {
    if (disposed) return;
    if (action.value === 'stop') {
      options.onStop();
      return;
    }
    await flushChecks();
    if (disposed || blockedReason.value) return;
    const patterns = searchPatterns.value.map(keptPattern);
    const searched = searchOptionsOf(query, patterns);
    baseline = cloneQuery(query);
    baseline.patterns = patterns;
    held = false;
    storedOptions.value = { ...query.options, codepages: [...query.options.codepages] };
    options.onSearch(searched);
  }

  /** Puts a record's query in the draft: one plain pattern into the input, several as chips. */
  function loadQuery(loaded: SearchQuery) {
    const single = loaded.patterns.length === 1 && !loaded.patterns[0].label ? loaded.patterns[0] : null;
    query.patterns.splice(0, query.patterns.length, ...(single ? [] : loaded.patterns.map(pattern => ({ ...pattern }))));
    Object.assign(query.scope, cloneQuery(loaded).scope);
    Object.assign(query.options, cloneQuery(loaded).options);
    input.value = single?.text ?? '';
    if (single) inputKind.value = single.kind;
    editing.value = null;
    editingLabel = null;
    baseline = cloneQuery(loaded);
    held = false;
  }

  function loadRecord(task: GlobalSearchHistoryEntry) {
    loadQuery(queryOfRecord(task));
  }

  /** The search is limited to a scope another page asked for, kept over records selected later. */
  function limitTo(scope: QueryScope) {
    Object.assign(query.scope, scope);
    held = true;
  }

  /** Whether the draft has changes not yet searched: an empty draft has none, a held one has. */
  const pristine = () => {
    if (held) return false;
    if (!searchPatterns.value.length) return true;
    return baseline !== null && sameQuery(query, baseline, searchPatterns.value);
  };

  // A record selected while the draft has no unsearched changes loads into it; a draft that
  // already runs that record's search stays as typed.
  watch(() => options.selectedTask()?.search_id ?? null, (searchId, previous) => {
    const task = options.selectedTask();
    if (!task || searchId === previous) return;
    const loaded = queryOfRecord(task);
    if (sameQuery(query, loaded, searchPatterns.value)) {
      baseline = loaded;
      return;
    }
    if (pristine()) loadQuery(loaded);
  });

  // The scope belongs to its evidence: another evidence starts on the whole of it.
  watch(options.imageId, () => {
    Object.assign(query.scope, defaultScope());
    baseline = null;
    held = false;
  }, { flush: 'sync' });

  onScopeDispose(() => {
    disposed = true;
    checkGeneration += 1;
    if (checkTimer !== null) clearTimeout(checkTimer);
  });

  return {
    query, input, inputKind, editing, flashed, checkFailed,
    inputPattern, searchPatterns, inputCheck, chipChecks, patternError, fieldErrors, fieldError,
    blockedReason, suggestsHex, action, matchesRecord,
    checkOf, flushChecks, addPattern, commitInput, editChip, removeChip, clearChips, replacePatterns, editLastChip,
    pasteLines, toggleKind, normalizeInput, submit, loadRecord, limitTo,
  };
}
