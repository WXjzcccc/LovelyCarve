import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DiskFsNode } from '../model/model';
import { useFileActions, type FileMenuScope } from './useFileActions';
import { useFileSelection } from './useFileSelection';

const mocks = vi.hoisted(() => ({ caseLink: vi.fn(), copyPending: vi.fn() }));
vi.mock('../../../lib/ipc/cases', () => ({ caseLink: mocks.caseLink }));
vi.mock('../../../composables/clipboard', () => ({ copyPending: mocks.copyPending, copyText: vi.fn() }));

const file = (id: string) => ({ id, name: `${id}.txt`, kind: 'file', size: 1 }) as DiskFsNode;

const dir = (id: string) => ({ id, name: id, kind: 'dir', size: 0 }) as DiskFsNode;

function actions(target: DiskFsNode, scope: FileMenuScope, checked: string[] = [], searchIn?: ReturnType<typeof vi.fn>) {
  const rows = [file('a'), file('b'), dir('docs'), dir('unalloc:0'), dir('part:2')];
  const selection = useFileSelection({ rows: () => rows, marqueeJustEnded: () => false });
  selection.checkedIds.value = new Set(checked);
  const closeMenu = vi.fn();
  const result = useFileActions({
    imageId: () => 'image-1', rows: () => rows, node: () => target, scope: () => scope,
    currentPath: () => '/', fullPathOf: node => `/${node.name}`, selection, closeMenu,
    exportFile: vi.fn(), exportDirectory: vi.fn(), digest: vi.fn(), identify: vi.fn(),
    setTag: vi.fn(), revealTagColumn: vi.fn(),
    searchIn: () => searchIn,
  });
  return { ...result, closeMenu };
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.caseLink.mockResolvedValue('lovelycarve://open?case=c');
});

describe('file row links', () => {
  it('copies the link of the one row the menu acts on', () => {
    const { onCopyLink, closeMenu } = actions(file('a'), 'row');
    onCopyLink();
    expect(closeMenu).toHaveBeenCalled();
    expect(mocks.caseLink).toHaveBeenCalledExactlyOnceWith({ imageId: 'image-1', nodeId: 'a' });
    expect(mocks.copyPending).toHaveBeenCalledExactlyOnceWith(expect.any(Promise), '链接');
  });

  it('copies no link for several checked rows', () => {
    const { onCopyLink, closeMenu } = actions(file('a'), 'checked', ['a', 'b']);
    onCopyLink();
    expect(closeMenu).toHaveBeenCalled();
    expect(mocks.caseLink).not.toHaveBeenCalled();
    expect(mocks.copyPending).not.toHaveBeenCalled();
  });
});

describe('searching in rows', () => {
  it('offers no search where the list has none', () => {
    expect(actions(dir('docs'), 'row').searchSummary.value).toBeNull();
  });

  it('limits a search to the row it was opened on', () => {
    const searchIn = vi.fn();
    const { searchSummary, onSearchIn, closeMenu } = actions(dir('docs'), 'row', [], searchIn);
    expect(searchSummary.value).toEqual({ count: 1, kind: 'dir' });
    onSearchIn();
    expect(closeMenu).toHaveBeenCalled();
    expect(searchIn).toHaveBeenCalledExactlyOnceWith([{ nodeId: 'docs', path: '/docs' }]);
  });

  it('limits a search to the checked rows the indexes hold', () => {
    const searchIn = vi.fn();
    const { searchSummary, onSearchIn } = actions(file('a'), 'checked', ['a', 'docs', 'unalloc:0'], searchIn);
    expect(searchSummary.value).toEqual({ count: 2, kind: null });
    onSearchIn();
    expect(searchIn).toHaveBeenCalledExactlyOnceWith([{ nodeId: 'a', path: '/a.txt' }, { nodeId: 'docs', path: '/docs' }]);
  });

  it('searches nothing for rows the indexes do not hold', () => {
    const searchIn = vi.fn();
    const { searchSummary, onSearchIn } = actions(dir('unalloc:0'), 'row', [], searchIn);
    expect(searchSummary.value).toEqual({ count: 0, kind: null });
    onSearchIn();
    expect(searchIn).not.toHaveBeenCalled();
  });
});