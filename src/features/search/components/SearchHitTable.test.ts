// @vitest-environment happy-dom
import { afterEach, expect, it, vi } from 'vitest';
import { createApp, h, nextTick, type App } from 'vue';
import SearchHitTable from './SearchHitTable.vue';
import type { GlobalSearchHit, GlobalSearchHitSort, SearchPattern } from '../../../lib/ipc/search';

const hit = (seq: number, context: string, overrides: Partial<GlobalSearchHit> = {}): GlobalSearchHit => ({
  hit_seq: seq, node_id: `ext4:part:0:${seq}`, volume_key: 'part:0', file_path: `part:0:/etc/file${seq}`,
  file_name: `file${seq}`, file_size: 128, file_offset: 6, match_len: 4, encoding: 'ASCII', pattern: 'pass',
  pattern_kind: 'keyword', match_count: 1, context_preview: context, context_full: context, md5: '', sha256: '',
  source_kind: 'file', ...overrides,
});

let app: App | null = null;
afterEach(() => {
  app?.unmount();
  app = null;
  document.body.replaceChildren();
});

interface MountOptions {
  view?: 'hits' | 'files';
  patterns?: SearchPattern[];
  sort?: GlobalSearchHitSort;
  selectedHitSeq?: number | null;
}

async function mount(hits: GlobalSearchHit[], options: MountOptions = {}) {
  const events = { select: vi.fn(), open: vi.fn(), showFile: vi.fn(), focusQuery: vi.fn(), sort: vi.fn(), searchText: vi.fn(), onlyPattern: vi.fn() };
  const host = document.createElement('div');
  document.body.append(host);
  app = createApp({
    render: () => h(SearchHitTable, {
      hits, hitsTotal: hits.length, loadingHits: false, selectedRunning: false, narrowed: false, readError: '',
      selectedHitSeq: options.selectedHitSeq ?? null, contextKey: 'disk:search', view: options.view ?? 'hits',
      patterns: options.patterns ?? [{ kind: 'text', text: 'pass' }], sort: options.sort ?? {}, sortable: true,
      onSelect: events.select, onOpen: events.open, onShowFile: events.showFile, onFocusQuery: events.focusQuery,
      onSort: events.sort, onSearchText: events.searchText, onOnlyPattern: events.onlyPattern,
    }),
  });
  app.mount(host);
  for (let index = 0; index < 4; index++) await nextTick();
  return { host, events };
}
const menuItem = (label: string) => [...document.querySelectorAll<HTMLButtonElement>('[role^=menuitem]')]
  .find(item => item.querySelector('.ui-context-menu-text')?.textContent === label);
const headers = (host: HTMLElement) => [...host.querySelectorAll('thead th')].map(header => header.textContent?.trim());
const rows = (host: HTMLElement) => host.querySelectorAll<HTMLElement>('tbody tr[data-index]');
async function key(row: HTMLElement, name: string) {
  row.dispatchEvent(new KeyboardEvent('keydown', { key: name, bubbles: true, cancelable: true }));
  await nextTick();
}

it('lists hits with their offset, and the pattern column only for several patterns', async () => {
  const { host } = await mount([hit(0, 'x pass y')]);
  expect(headers(host)).toEqual(['文件', '路径 / 来源', '偏移', '命中内容']);
  expect(host.querySelector('.offset-cell')?.textContent).toBe('6h');
  app?.unmount();
  const several = await mount([hit(0, 'x pass y'), hit(1, '13812345678', { pattern: '1\\d{10}', pattern_kind: 'regex' })], {
    patterns: [{ kind: 'text', text: 'pass' }, { kind: 'regex', text: '1\\d{10}', label: '手机号' }],
  });
  expect(headers(several.host)).toEqual(['文件', '路径 / 来源', '偏移', '模式', '命中内容']);
  expect([...several.host.querySelectorAll('.pattern-cell')].map(cell => cell.textContent?.trim())).toEqual(['pass', '手机号']);
});

it('opens only the menu on right-click; the menu shows details and locates the source file', async () => {
  const { host, events } = await mount([hit(0, 'x pass y'), hit(1, 'pass')]);
  const row = rows(host)[1];
  row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
  await nextTick();
  await nextTick();
  expect(events.select).not.toHaveBeenCalled();
  expect(menuItem('查看详情')).toBeDefined();
  menuItem('定位源文件')!.click();
  await nextTick();
  expect(events.open).toHaveBeenCalledWith(expect.objectContaining({ hit_seq: 1 }));

  row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
  await nextTick();
  await nextTick();
  menuItem('查看详情')!.click();
  await nextTick();
  expect(events.select).toHaveBeenCalledWith(1);
});

it('splits a context without a stored position around the match nearest its hit', async () => {
  const { host } = await mount([hit(0, 'pass: pass word', { file_offset: 6 })]);
  const cell = host.querySelector('.context-preview')!;
  expect(cell.querySelector('.context-side.before')?.textContent).toBe('pass: ');
  expect(cell.querySelector('.context-anchor')?.textContent).toBe('pass');
  expect(cell.querySelector('.context-side.after')?.textContent).toBe(' word');
  expect(cell.querySelector('.context-side.before mark')?.textContent).toBe('pass');
});

it('centers the match where the backend located it, a regex match or bytes alike', async () => {
  const regex = hit(0, '', { pattern: '1\\d{10}', pattern_kind: 'regex', context_full: 'tel:\n13812345678 end', match_start: 5, match_chars: 11 });
  const bytes = hit(1, '', { pattern: '50 4B', pattern_kind: 'hex', encoding: '', context_full: '00 50 4B 03', match_start: 3, match_chars: 5 });
  const { host, events } = await mount([regex, bytes], { patterns: [{ kind: 'regex', text: '1\\d{10}' }, { kind: 'hex', text: '50 4B' }] });
  const cells = [...host.querySelectorAll('.context-preview')].map(cell => [
    cell.querySelector('.context-side.before')?.textContent, cell.querySelector('.context-anchor')?.textContent, cell.querySelector('.context-side.after')?.textContent,
  ]);
  expect(cells).toEqual([['tel: / ', '13812345678', ' end'], ['00 ', '50 4B', ' 03']]);
  // The matched text of a text hit can be searched; bytes cannot.
  rows(host)[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
  await nextTick();
  await nextTick();
  menuItem('用命中的内容搜索')!.click();
  expect(events.searchText).toHaveBeenCalledWith('13812345678');
  rows(host)[1].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
  await nextTick();
  await nextTick();
  expect(menuItem('用命中的内容搜索')).toBeUndefined();
});

it('moves the selection with the keys and keeps one tab stop', async () => {
  const { host, events } = await mount([hit(0, 'a pass'), hit(1, 'b pass'), hit(2, 'c pass')], { selectedHitSeq: 1 });
  expect([...rows(host)].map(row => row.tabIndex)).toEqual([-1, 0, -1]);
  await key(rows(host)[1], 'ArrowDown');
  expect(events.select).toHaveBeenLastCalledWith(2);
  await key(rows(host)[1], 'Home');
  expect(events.select).toHaveBeenLastCalledWith(0);
  await key(rows(host)[1], 'End');
  expect(events.select).toHaveBeenLastCalledWith(2);
  await key(rows(host)[1], 'Enter');
  expect(events.open).toHaveBeenCalledWith(expect.objectContaining({ hit_seq: 1 }));
  await key(rows(host)[0], 'ArrowUp');
  expect(events.focusQuery).toHaveBeenCalledOnce();
});

it('shows files with their hit count and goes into a file with Enter', async () => {
  const { host, events } = await mount([hit(0, 'a pass', { match_count: 7 })], { view: 'files' });
  expect(headers(host)).toEqual(['文件', '路径 / 来源', '大小', '命中数', '首个命中内容']);
  expect(host.querySelector('.count-cell')?.textContent).toBe('7');
  await key(rows(host)[0], 'Enter');
  expect(events.showFile).toHaveBeenCalledWith(expect.objectContaining({ hit_seq: 0 }));
  expect(events.open).not.toHaveBeenCalled();
});

it('sorts by a column from its header', async () => {
  const { host, events } = await mount([hit(0, 'a pass')], { sort: { key: 'offset', desc: true } });
  const offset = [...host.querySelectorAll('thead th')].find(header => header.textContent?.includes('偏移'))!;
  expect(offset.getAttribute('aria-sort')).toBe('descending');
  (host.querySelector('thead th .th-sort') as HTMLButtonElement).click();
  expect(events.sort).toHaveBeenCalledWith('name');
});
