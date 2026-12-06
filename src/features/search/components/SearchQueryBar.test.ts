// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createApp, defineComponent, h, nextTick, ref, type App } from 'vue';
import type { GlobalSearchHistoryEntry, GlobalSearchOptions, SearchPatternCheck } from '../../../lib/ipc/search';
import { useSearchPresets } from '../composables/useSearchPresets';
import { useSearchQuery } from '../composables/useSearchQuery';
import SearchQueryBar from './SearchQueryBar.vue';

const ipc = vi.hoisted(() => ({ check: vi.fn(), presets: vi.fn(), probe: vi.fn() }));
vi.mock('../../../lib/ipc/search', () => ({
  globalSearchCheck: ipc.check, globalSearchProbe: ipc.probe, searchPresetList: ipc.presets, searchPresetSave: vi.fn(), searchPresetDelete: vi.fn(),
  searchPresetImport: vi.fn(), searchPresetExport: vi.fn(), searchWordListRead: vi.fn(),
}));
vi.mock('../../../lib/ipc/fs/query', () => ({ fsChildren: vi.fn(async () => []), fsSourceLocate: vi.fn() }));

const searched = vi.fn<(options: GlobalSearchOptions) => void>();
const stopped = vi.fn();
const selected = ref<GlobalSearchHistoryEntry | null>(null);
let app: App | null = null;
let search: ReturnType<typeof useSearchQuery>;

/** Checks every pattern valid, except an unclosed class and text that reads like bytes. */
function check({ options }: { options: GlobalSearchOptions }): SearchPatternCheck[] {
  return options.patterns.map(pattern => {
    if (pattern.kind === 'regex' && pattern.text.includes('[a')) {
      return { kind: 'regex', text: pattern.text, normalized: pattern.text, valid: false, encodings: [], issue: { code: 'regexClassUnclosed', message: 'unclosed class', start: 3, end: 4 } };
    }
    const hexLike = pattern.kind === 'text' && /^[0-9a-f]{2}( [0-9a-f]{2})+$/i.test(pattern.text);
    return { kind: pattern.kind, text: pattern.text, normalized: pattern.kind === 'hex' ? pattern.text.toUpperCase() : pattern.text, valid: true, encodings: ['UTF-8'], ...(hexLike ? { suggestion: 'hex' as const } : {}) };
  });
}

function record(overrides: Partial<GlobalSearchHistoryEntry> = {}): GlobalSearchHistoryEntry {
  return {
    search_id: 'search-1', image_id: 'image', keywords: [], regexes: [], codepages: ['UTF-8', 'UTF-16LE', 'UTF-16BE', 'GBK'],
    match_case: false, search_deleted: true, search_empty_space: false, calc_hash: false,
    scope_json: '{"partitions":[],"tags":[],"treeNodes":[]}', status: 'success', error: null, started_ms: 1, finished_ms: 2,
    files_total: 1, files_scanned: 1, matched_file_count: 0, total_matches: 0, record_count: 0, read_errors: 0, truncated: false,
    patterns: [{ kind: 'text', text: 'password' }], per_file_cap: 100, global_cap: 200_000, stop_after_first: false,
    tree_paths: [], file_conditions: {}, query_key: 'key', pinned: false, bytes_scanned: 0,
    ...overrides,
  };
}

async function settle() {
  for (let index = 0; index < 6; index++) await nextTick();
}

async function mount() {
  const host = document.createElement('div');
  document.body.append(host);
  const Harness = defineComponent({
    setup() {
      search = useSearchQuery({ imageId: () => 'image', selectedTask: () => selected.value, running: () => false, onSearch: searched, onStop: stopped });
      const presets = useSearchPresets();
      return () => h(SearchQueryBar, { imageId: 'image', search, presets, running: false, stopping: false, progressPercent: null, volumes: [], volumesLoading: false, volumeLabel: (key: string) => key });
    },
  });
  app = createApp(Harness);
  app.mount(host);
  await settle();
}

const input = () => document.querySelector('.query-input input') as HTMLInputElement;
const chips = () => [...document.querySelectorAll('.query-chip:not(.condition) .query-chip-text')].map(chip => chip.textContent);
const submitButton = () => document.querySelector('.query-submit') as HTMLButtonElement;

async function type(text: string) {
  input().value = text;
  input().dispatchEvent(new Event('input'));
  await settle();
}

async function press(key: string, init: KeyboardEventInit = {}, target: HTMLElement = input()) {
  // Vue drops an event not later than its listener's attachment, and the fake clock stands still.
  await vi.advanceTimersByTimeAsync(1);
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }));
  await settle();
}

/** Lets the paused checks run and come back. */
async function checked() {
  await vi.advanceTimersByTimeAsync(250);
  await settle();
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.useFakeTimers();
  localStorage.clear();
  selected.value = null;
  ipc.check.mockImplementation(async (args: { options: GlobalSearchOptions }) => check(args));
  ipc.presets.mockResolvedValue([
    { id: 'password-words', name: '口令关键词', group: '凭据', builtin: true, patterns: [{ kind: 'text', text: 'password' }, { kind: 'text', text: '密码' }] },
  ]);
});

afterEach(() => {
  app?.unmount();
  app = null;
  document.body.replaceChildren();
  vi.useRealTimers();
});

describe('query bar', () => {
  it('adds a pattern with Shift+Enter and searches the chips with the input on Enter', async () => {
    await mount();
    await type('password');
    await press('Enter', { shiftKey: true });
    expect(chips()).toEqual(['password']);
    expect(input().value).toBe('');
    await type('secret');
    await press('Enter');
    await checked();
    expect(searched).toHaveBeenCalledOnce();
    expect(searched.mock.calls[0][0].patterns).toEqual([{ kind: 'text', text: 'password' }, { kind: 'text', text: 'secret' }]);
  });

  it('does not search while an input method composes', async () => {
    await mount();
    await type('密码');
    await press('Enter', { isComposing: true });
    await press('Enter', { keyCode: 229 });
    await checked();
    expect(searched).not.toHaveBeenCalled();
  });

  it('turns pasted lines into chips by their kind and flashes a repeated pattern', async () => {
    await mount();
    await type('password');
    await press('Enter', { shiftKey: true });
    const paste = new Event('paste', { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(paste, 'clipboardData', { value: { getData: () => 'admin\nre:[0-9]{3,5}\nhex:50 4b\npassword' } });
    input().dispatchEvent(paste);
    await settle();
    expect(paste.defaultPrevented).toBe(true);
    expect(chips()).toEqual(['password', 'admin', '[0-9]{3,5}', '50 4b']);
    expect(search.flashed.value).toBe(0);
    expect([...document.querySelectorAll('.query-chip')].map(chip => chip.className)).toContain('query-chip kind-regex');
  });

  it('marks a pattern that fails its check and holds the search back', async () => {
    await mount();
    await press('r', { code: 'KeyR', altKey: true });
    expect(search.inputKind.value).toBe('regex');
    await type('ab([a');
    await checked();
    expect(input().getAttribute('aria-invalid')).toBe('true');
    const error = document.querySelector('.query-error');
    expect(error?.textContent).toBe('正则第 4 列：字符类未闭合');
    expect(input().getAttribute('aria-describedby')).toBe(error?.id);
    expect(submitButton().disabled).toBe(true);
    expect(submitButton().title).toBe('正则第 4 列：字符类未闭合');
    await press('Enter');
    await checked();
    expect(searched).not.toHaveBeenCalled();
  });

  it('takes the last chip back with Backspace in an empty input', async () => {
    await mount();
    await press('h', { code: 'KeyH', altKey: true });
    await type('50 4b');
    await checked();
    await press('Enter', { shiftKey: true });
    // The chip keeps the bytes as the search runs them.
    expect(chips()).toEqual(['50 4B']);
    await press('Backspace');
    expect(chips()).toEqual([]);
    expect([input().value, search.inputKind.value]).toEqual(['50 4B', 'hex']);
  });

  it('switches the kinds and the case with Alt, a second press back to text', async () => {
    await mount();
    await press('r', { code: 'KeyR', altKey: true });
    await press('r', { code: 'KeyR', altKey: true });
    expect(search.inputKind.value).toBe('text');
    await press('c', { code: 'KeyC', altKey: true });
    expect(search.query.options.matchCase).toBe(true);
    expect(document.querySelector('.query-chip.condition')?.textContent).toContain('区分大小写');
  });

  it('offers hex for text that reads like bytes', async () => {
    await mount();
    await type('50 4b 03 04');
    await checked();
    const offer = [...document.querySelectorAll('.query-suggestion')][0] as HTMLButtonElement;
    expect(offer.textContent).toContain('按十六进制搜索');
    offer.click();
    await settle();
    expect(search.inputKind.value).toBe('hex');
  });

  it('adds and takes off the patterns of a preset from its list', async () => {
    await mount();
    await type('admin');
    await press('Enter', { shiftKey: true });
    const presetButton = [...document.querySelectorAll<HTMLButtonElement>('.query-row .ui-btn')].find(button => button.textContent?.includes('预设'))!;
    presetButton.click();
    await settle();
    const box = () => document.querySelector<HTMLInputElement>('.preset-row input')!;
    expect(box().checked).toBe(false);
    box().checked = true;
    box().dispatchEvent(new Event('change'));
    await settle();
    expect(chips()).toEqual(['admin', 'password', '密码']);
    expect(box().checked).toBe(true);
    box().checked = false;
    box().dispatchEvent(new Event('change'));
    await settle();
    expect(chips()).toEqual(['admin']);
  });

  it('loads a selected record into an untouched draft and keeps a draft with changes', async () => {
    await mount();
    selected.value = record();
    await settle();
    expect(input().value).toBe('password');
    expect(submitButton().textContent).toContain('重新搜索');
    await type('password2');
    expect(submitButton().textContent).toContain('搜索');
    selected.value = record({ search_id: 'search-2', patterns: [{ kind: 'regex', text: '\\d+' }, { kind: 'text', text: 'x' }] });
    await settle();
    expect([input().value, chips()]).toEqual(['password2', []]);
    // The record menu's load replaces the draft all the same.
    search.loadRecord(selected.value);
    await settle();
    expect([input().value, chips()]).toEqual(['', ['\\d+', 'x']]);
  });

  it('matches a sample with the query and marks the matches', async () => {
    await mount();
    await type('password');
    ipc.probe.mockResolvedValue({ matches: [{ pattern: 0, start: 3, end: 11, encodings: ['UTF-8'] }, { pattern: 0, start: 15, end: 23, encodings: ['UTF-8', 'GBK'] }], truncated: false });
    (document.querySelector('[aria-label="试匹配"]') as HTMLButtonElement).click();
    await settle();
    const sample = document.querySelector('.probe-input') as HTMLTextAreaElement;
    expect(document.activeElement).toBe(sample);
    sample.value = 'my password is password1';
    sample.dispatchEvent(new Event('input'));
    await settle();
    expect(ipc.probe).not.toHaveBeenCalled();
    await checked();
    expect(ipc.probe).toHaveBeenCalledExactlyOnceWith({
      options: expect.objectContaining({ patterns: [{ kind: 'text', text: 'password' }] }),
      sample: 'my password is password1',
    });
    const marks = () => [...document.querySelectorAll('.probe-backdrop mark')].map(mark => mark.textContent);
    expect(marks()).toEqual(['password', 'password']);
    expect(document.querySelector('.probe-total')?.textContent).toBe('2 处匹配');
    expect(document.querySelector('.probe-pattern')?.textContent).toBe('password2');
    // A changed sample shows no marks until its own answer.
    sample.value = 'my password';
    sample.dispatchEvent(new Event('input'));
    await settle();
    expect(marks()).toEqual([]);
    await press('Escape', {}, sample);
    expect(document.querySelector('.probe-input')).toBeNull();
    expect(document.activeElement).toBe(input());
  });
});