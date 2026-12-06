// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createApp, nextTick, type App } from 'vue';
import SearchResultsPanel from './SearchResultsPanel.vue';
import { requestSearchFocus, requestSearchScope } from '../api';
import type { GlobalSearchHistoryEntry } from '../../../lib/ipc/search';
import type { UnlistenFn } from '../../../lib/ipc/events';

const ipc = vi.hoisted(() => ({
  history: vi.fn(), start: vi.fn(), hits: vi.fn(), progress: vi.fn(), unlisten: vi.fn(), notify: vi.fn(), check: vi.fn(),
}));
vi.mock('../../../lib/ipc/search', () => ({
  globalSearchHistoryList: ipc.history, globalSearchHitsPage: ipc.hits, globalSearchStart: ipc.start,
  onGlobalSearchProgress: ipc.progress, globalSearchExport: vi.fn(), globalSearchHistoryDelete: vi.fn(),
  globalSearchHash: vi.fn(), globalSearchHashTaskId: (searchId: string) => `search-hash:${searchId}`,
  globalSearchCheck: ipc.check, globalSearchHistoryPin: vi.fn(),
  globalSearchFacets: async ({ searchId }: { searchId: string }) => ({ search_id: searchId, total: 0, patterns: [], source_kinds: [], encodings: [], volumes: [] }),
  searchPresetList: async () => [{ id: 'zip', name: 'ZIP', group: '文件特征', builtin: true, patterns: [{ kind: 'hex', text: '50 4B 03 04', label: 'ZIP' }] }],
  searchPresetSave: vi.fn(), searchPresetDelete: vi.fn(), searchPresetImport: vi.fn(), searchPresetExport: vi.fn(), searchWordListRead: vi.fn(),
}));
vi.mock('../../../lib/ipc/fs/query', () => ({ fsChildren: vi.fn(async () => []), fsSourceLocate: vi.fn() }));
vi.mock('../../../lib/ipc/taskRuntime', () => ({ taskCancel: vi.fn(), onTaskProgress: async () => () => {} }));
vi.mock('../../../composables/useToast', () => ({ notifyError: ipc.notify, notifyInfo: vi.fn(), notifyExportSuccess: vi.fn() }));

const runningTask: GlobalSearchHistoryEntry = {
  search_id: 'search-a', image_id: 'disk-a', keywords: ['password'], regexes: [], codepages: ['UTF-8'],
  match_case: false, search_deleted: false, search_empty_space: false, calc_hash: false, scope_json: '{}',
  status: 'running', error: null, started_ms: 1, finished_ms: null, files_total: 10, files_scanned: 0,
  matched_file_count: 0, total_matches: 0, record_count: 0, read_errors: 0, truncated: false,
  patterns: [{ kind: 'text', text: 'password' }], per_file_cap: 100, global_cap: 200_000, stop_after_first: false,
  tree_paths: [], file_conditions: {}, query_key: 'key', pinned: false, bytes_scanned: 0,
};
let app: App | null;
let warnings: ReturnType<typeof vi.spyOn>;
async function settle() { for (let index = 0; index < 12; index++) await nextTick(); }
async function mount() {
  const host = document.createElement('div');
  document.body.append(host);
  app = createApp(SearchResultsPanel, { imageId: 'disk-a' });
  app.mount(host);
  await settle();
}
function unmount() { app?.unmount(); app = null; }
function progress() {
  ipc.progress.mock.calls[0][0]({ payload: {
    image_id: 'disk-a', search_id: 'search-a', files_done: 2, files_total: 10, hits: 0, matched_files: 0,
  } });
}
beforeEach(() => {
  vi.resetAllMocks();
  vi.useFakeTimers();
  localStorage.clear();
  ipc.check.mockImplementation(async ({ options }: { options: { patterns: { kind: string; text: string }[] } }) =>
    options.patterns.map(pattern => ({ ...pattern, normalized: pattern.text, valid: true, encodings: ['UTF-8'] })));
  warnings = vi.spyOn(console, 'warn').mockImplementation(() => {});
  ipc.history.mockResolvedValue([]);
  ipc.hits.mockResolvedValue({ search_id: 'search-a', items: [], total: 0 });
  ipc.progress.mockResolvedValue(ipc.unlisten);
});
afterEach(() => {
  unmount();
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('global search subscription lifecycle', () => {
  it('registers cleanup in setup without Vue lifecycle warnings', async () => {
    await mount();
    expect(warnings.mock.calls.flat().join(' ')).not.toContain('no active component instance');
    expect(ipc.unlisten).not.toHaveBeenCalled();
    unmount();
    expect(ipc.unlisten).toHaveBeenCalledOnce();
  });

  it('releases a subscription that resolves after the component is unmounted', async () => {
    let resolve!: (cleanup: UnlistenFn) => void;
    ipc.progress.mockReturnValueOnce(new Promise<UnlistenFn>(finish => { resolve = finish; }));
    await mount();
    unmount();
    resolve(ipc.unlisten);
    await settle();
    expect(ipc.unlisten).toHaveBeenCalledOnce();
    expect(warnings.mock.calls.flat().join(' ')).not.toContain('no active component instance');
  });

  it('reports subscription failure without an unhandled rejection', async () => {
    ipc.progress.mockRejectedValueOnce(new Error('event service unavailable'));
    await mount();
    expect(ipc.notify).toHaveBeenCalledExactlyOnceWith('订阅搜索进度失败', 'Error: event service unavailable');
  });

  it('cancels queued polling and ignores late events after unmount', async () => {
    ipc.history.mockResolvedValue([runningTask]);
    await mount();
    expect(ipc.hits).toHaveBeenCalledOnce();
    ipc.hits.mockClear();
    progress();
    unmount();
    progress();
    await vi.advanceTimersByTimeAsync(500);
    expect(ipc.unlisten).toHaveBeenCalledOnce();
    expect(ipc.hits).not.toHaveBeenCalled();
  });

  it('keeps progress polling active while mounted and reports read errors', async () => {
    ipc.history.mockResolvedValue([runningTask]);
    await mount();
    ipc.hits.mockClear();
    ipc.hits.mockRejectedValueOnce(new Error('read failed'));
    progress();
    await vi.advanceTimersByTimeAsync(200);
    expect(ipc.hits).toHaveBeenCalledOnce();
    expect(document.querySelector('.result-read-error')?.textContent).toContain('read failed');
    expect(document.body.textContent).not.toContain('本次搜索没有命中');
    progress();
    await vi.advanceTimersByTimeAsync(200);
    expect(ipc.hits).toHaveBeenCalledTimes(2);
    expect(document.querySelector('.result-read-error')).toBeNull();
  });

  it('does not report a delayed history error after unmount', async () => {
    let reject!: (error: Error) => void;
    ipc.history.mockReturnValueOnce(new Promise((_resolve, fail) => { reject = fail; }));
    await mount();
    unmount();
    reject(new Error('late history error'));
    await settle();
    expect(ipc.notify).not.toHaveBeenCalled();
  });
});


describe('search history visibility', () => {
  it('starts open', async () => {
    await mount();
    expect((document.querySelector('.task-pane') as HTMLElement).style.display).not.toBe('none');
  });

  it('keeps a manual collapse during progress refresh and after a remount', async () => {
    ipc.history.mockResolvedValue([runningTask]);
    await mount();
    const pane = document.querySelector('.task-pane') as HTMLElement;
    expect(pane.style.display).not.toBe('none');
    (document.querySelector('[aria-label="收起搜索记录"]') as HTMLButtonElement).click();
    await settle();
    await vi.advanceTimersByTimeAsync(500);
    expect(pane.style.display).toBe('none');
    progress();
    await vi.advanceTimersByTimeAsync(500);
    expect(pane.style.display).toBe('none');
    unmount();
    await mount();
    expect((document.querySelector('.task-pane') as HTMLElement).style.display).toBe('none');
  });
});


it('searches the typed pattern with Enter and lists the new record', async () => {
  await mount();
  const input = document.querySelector('.query-input input') as HTMLInputElement;
  input.value = 'password'; input.dispatchEvent(new Event('input')); await settle();
  ipc.start.mockImplementation(async ({ searchId }: { searchId: string }) => {
    ipc.history.mockResolvedValue([{ ...runningTask, search_id: searchId, status: 'success' }]);
    return { status: 'success', record_count: 0 };
  });
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  await vi.advanceTimersByTimeAsync(300); await settle();
  expect(ipc.check).toHaveBeenCalled();
  expect(ipc.start).toHaveBeenCalledOnce();
  expect(ipc.start.mock.calls[0][0].options.patterns).toEqual([{ kind: 'text', text: 'password' }]);
  await vi.advanceTimersByTimeAsync(500); await settle();
  expect(document.querySelector('.task-title')?.textContent).toContain('password');
  // The draft is the record's query: the main button runs it again.
  expect(document.querySelector('.query-submit')?.textContent).toContain('重新搜索');
});

it('offers retry for a completed search read without claiming it had no hits', async () => {
  ipc.history.mockResolvedValue([{ ...runningTask, status: 'success' }]);
  ipc.hits.mockRejectedValueOnce(new Error('结果不可读')); await mount();
  expect(document.querySelector('.result-read-error')?.textContent).toContain('结果不可读');
  expect(document.body.textContent).not.toContain('本次搜索没有命中');
  (document.querySelector('.result-read-error button') as HTMLButtonElement).click(); await settle();
  expect(document.querySelector('.result-read-error')).toBeNull();
  expect(document.body.textContent).toContain('本次搜索没有命中');
});

it('names the volumes a search had no complete index of', async () => {
  ipc.history.mockResolvedValue([{ ...runningTask, status: 'success', unindexed: ['part:1', 'part:3'] }]); await mount();
  const badge = document.querySelector('.footer-warning') as HTMLButtonElement;
  expect(badge.textContent).toContain('不完整');
  badge.click(); await settle();
  const item = document.querySelector('.footer-warnings li');
  expect([item?.querySelector('strong')?.textContent, [...(item?.querySelectorAll('.footer-warning-detail') ?? [])].map(detail => detail.textContent)])
    .toEqual(['2 个卷没有完整索引', ['part:1', 'part:3']]);
});

it('renders an indeterminate fill when a running search has no progress total', async () => {
  ipc.history.mockResolvedValue([runningTask]); await mount();
  expect(document.querySelector('.query-progress.indeterminate > span')).not.toBeNull();
  expect(document.querySelector('.task-progress.indeterminate > span')).not.toBeNull();
  expect(document.querySelector('[role="progressbar"]')?.hasAttribute('aria-valuenow')).toBe(false);
});

it('lists the presets before the first search, one click adding a preset to the query', async () => {
  await mount();
  const preset = [...document.querySelectorAll<HTMLButtonElement>('.preset-start .ui-btn')].find(button => button.textContent?.includes('ZIP'))!;
  expect(document.querySelector('.preset-start-title')?.textContent).toBe('文件特征');
  preset.click(); await settle();
  expect([...document.querySelectorAll('.query-chip:not(.condition) .query-chip-text')].map(chip => chip.textContent)).toEqual(['ZIP']);
});

it('retries an unreadable history from the landing page', async () => {
  ipc.history.mockRejectedValueOnce(new Error('记录不可读')); await mount();
  expect(document.querySelector('.workspace-start')?.textContent).toContain('记录不可读');
  expect(document.body.textContent).not.toContain('还没有搜索记录');
  (document.querySelector('.workspace-start .primary') as HTMLButtonElement).click(); await settle();
  expect(document.querySelector('.workspace-start')?.textContent).toContain('还没有搜索记录');
});

it('opens on the nodes the file list asks for, input focused, nothing searched', async () => {
  // The record selected when the history loads does not replace the asked scope.
  ipc.history.mockResolvedValue([{ ...runningTask, status: 'success', finished_ms: 2, scope_json: '{"partitions":["part:2"],"tags":[],"treeNodes":[]}' }]);
  requestSearchScope('disk-a', [{ nodeId: 'p0-docs', path: '/docs' }, { nodeId: 'p0-note', path: '/note.txt' }]);
  await mount();
  const chips = [...document.querySelectorAll('.query-chip.condition .query-chip-text')].map(chip => chip.textContent);
  expect(chips).toEqual(['目录 /docs、/note.txt']);
  expect(document.activeElement).toBe(document.querySelector('.query-input input'));
  expect(ipc.start).not.toHaveBeenCalled();
});

it('focuses and selects the query input on request', async () => {
  await mount();
  const input = document.querySelector('.query-input input') as HTMLInputElement;
  input.value = 'password'; input.dispatchEvent(new Event('input')); input.blur(); await settle();
  requestSearchFocus(); await settle();
  expect(document.activeElement).toBe(input);
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 8]);
});