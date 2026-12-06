import { describe, expect, it } from 'vitest';
import type { GlobalSearchHistoryEntry } from '../../../lib/ipc/search';
import {
  conditionChips,
  createQuery,
  defaultOptions,
  emptySpaceApplies,
  formatPatternLines,
  formatSizeLimit,
  parseExtensions,
  parsePatternLines,
  parseSizeInput,
  patternIssueText,
  patternKey,
  queryFieldErrors,
  queryOfRecord,
  querySummary,
  resetCondition,
  restoreOptions,
  sameQuery,
  scopeOfNodes,
  searchOptionsOf,
  type SearchQuery,
} from './searchQuery';

function entry(overrides: Partial<GlobalSearchHistoryEntry> = {}): GlobalSearchHistoryEntry {
  return {
    search_id: 'search-1', image_id: 'image', keywords: ['password'], regexes: [], codepages: ['UTF-8', 'GBK'],
    match_case: false, search_deleted: true, search_empty_space: false, calc_hash: false,
    scope_json: '{"partitions":[],"tags":[],"treeNodes":[]}', status: 'success', error: null,
    started_ms: 1, finished_ms: 2, files_total: 1, files_scanned: 1, matched_file_count: 1, total_matches: 1,
    record_count: 1, read_errors: 0, truncated: false, patterns: [{ kind: 'text', text: 'password' }],
    per_file_cap: 100, global_cap: 200_000, stop_after_first: false, tree_paths: [], file_conditions: {},
    query_key: 'key', pinned: false, bytes_scanned: 0,
    ...overrides,
  };
}

describe('pattern lines', () => {
  it('splits at line breaks only and reads kind prefixes', () => {
    expect(parsePatternLines('password\r\n  re:[0-9]{3,5}  \n\nhex: 50 4B 03 04\na,b', 'text')).toEqual([
      { kind: 'text', text: 'password' },
      { kind: 'regex', text: '[0-9]{3,5}' },
      { kind: 'hex', text: '50 4B 03 04' },
      { kind: 'text', text: 'a,b' },
    ]);
    expect(parsePatternLines('\\d+\nTEXT:re:x', 'regex')).toEqual([
      { kind: 'regex', text: '\\d+' },
      { kind: 'text', text: 're:x' },
    ]);
  });

  it('writes patterns back the way they are read', () => {
    const patterns = [
      { kind: 'text' as const, text: 'password' },
      { kind: 'regex' as const, text: '\\d{11}' },
      { kind: 'hex' as const, text: '50 4B' },
      { kind: 'text' as const, text: 'hex:not hex' },
    ];
    const text = formatPatternLines(patterns);
    expect(text).toBe('password\nre:\\d{11}\nhex:50 4B\ntext:hex:not hex');
    expect(parsePatternLines(text, 'text')).toEqual(patterns);
  });

  it('compares patterns by kind and text', () => {
    expect(patternKey({ kind: 'hex', text: ' 50  4b ' })).toBe(patternKey({ kind: 'hex', text: '50 4B' }));
    expect(patternKey({ kind: 'text', text: 'a' })).not.toBe(patternKey({ kind: 'regex', text: 'a' }));
    expect(patternKey({ kind: 'text', text: 'Password' })).not.toBe(patternKey({ kind: 'text', text: 'password' }));
  });
});

describe('file conditions', () => {
  it('reads sizes with binary units', () => {
    expect(parseSizeInput('')).toBeNull();
    expect(parseSizeInput('4096')).toBe(4096);
    expect(parseSizeInput('512K')).toBe(512 * 1024);
    expect(parseSizeInput('1.5 MiB')).toBe(1.5 * 1024 * 1024);
    expect(parseSizeInput('2g')).toBe(2 * 1024 ** 3);
    expect(parseSizeInput('1 parsec')).toBeUndefined();
    expect(parseSizeInput('-1')).toBeUndefined();
    expect(formatSizeLimit(1024 * 1024)).toBe('1 MiB');
    expect(formatSizeLimit(1536)).toBe('1,536 B');
  });

  it('reads extensions without dots and case', () => {
    expect(parseExtensions('.DB, sqlite、*.log  db')).toEqual(['db', 'sqlite', 'log']);
  });

  it('keeps unallocated space to the whole evidence and partitions without file conditions', () => {
    const query = createQuery();
    expect(emptySpaceApplies(query.scope)).toBe(true);
    query.scope.mode = 'tags';
    expect(emptySpaceApplies(query.scope)).toBe(false);
    query.scope.mode = 'partitions';
    query.scope.extensions = ['db'];
    expect(emptySpaceApplies(query.scope)).toBe(false);
  });

  it('reports fields out of range', () => {
    const query = createQuery();
    expect(queryFieldErrors(query)).toEqual({ codepages: null, perFileCap: null, globalCap: null, size: null });
    query.options.codepages = [];
    query.options.perFileCap = 0;
    query.options.globalCap = 1.5;
    query.scope.minSize = 10;
    query.scope.maxSize = 5;
    expect(Object.values(queryFieldErrors(query)).every(Boolean)).toBe(true);
  });
});

describe('search options and records', () => {
  function sample(): SearchQuery {
    const query = createQuery();
    query.patterns = [{ kind: 'regex', text: '1[3-9][0-9]{9}', label: '手机号' }, { kind: 'hex', text: '50 4B 03 04' }];
    query.scope = {
      mode: 'tree', partitions: ['part:1'], tags: [], tree: [{ nodeId: 'n1', path: 'part:2:/Users' }],
      nameGlob: ' *.db ', extensions: ['db'], minSize: 1024, maxSize: null,
    };
    query.options = { ...defaultOptions(), codepages: ['GBK', 'UTF-8'], matchCase: true, searchEmptySpace: true, perFileCap: 5 };
    return query;
  }

  it('builds the options of the scope mode in force', () => {
    expect(searchOptionsOf(sample())).toEqual({
      patterns: [{ kind: 'regex', text: '1[3-9][0-9]{9}', label: '手机号' }, { kind: 'hex', text: '50 4B 03 04' }],
      keys: [], regexes: [], codepages: ['UTF-8', 'GBK'],
      match_case: true, search_deleted: true, search_empty_space: false, calc_hash: false,
      scope: {
        partitions: [], tags: [], tree_nodes: ['n1'], tree_paths: ['part:2:/Users'],
        name_glob: '*.db', extensions: ['db'], min_size: 1024, max_size: null,
      },
      per_file_cap: 5, stop_after_first: false, global_cap: 200_000,
    });
  });

  it('reads back the query a record ran', () => {
    const query = sample();
    const options = searchOptionsOf(query);
    const record = entry({
      patterns: options.patterns, codepages: options.codepages, match_case: true, search_empty_space: false,
      scope_json: JSON.stringify({ partitions: [], tags: [], treeNodes: ['n1'] }),
      tree_paths: ['part:2:/Users'], file_conditions: { name_glob: '*.db', extensions: ['db'], min_size: 1024 },
      per_file_cap: 5,
    });
    const read = queryOfRecord(record);
    expect(read.scope).toEqual({ ...query.scope, partitions: [], nameGlob: '*.db' });
    expect(sameQuery(read, query)).toBe(true);
    // Preset names and display paths are not part of the search.
    read.patterns[0].label = undefined;
    read.scope.tree[0].path = 'elsewhere';
    expect(sameQuery(read, query)).toBe(true);
    read.options.globalCap = 10;
    expect(sameQuery(read, query)).toBe(false);
  });

  it('reads a record without a scope or encodings as the whole evidence in every encoding', () => {
    const read = queryOfRecord(entry({ scope_json: 'not json', codepages: [] }));
    expect(read.scope.mode).toBe('image');
    expect(read.options.codepages).toEqual(['ASCII', 'UTF-8', 'UTF-16LE', 'UTF-16BE', 'GBK']);
  });

  it('compares the patterns in order and the lists as sets', () => {
    const left = createQuery();
    left.patterns = [{ kind: 'text', text: 'a' }, { kind: 'text', text: 'b' }];
    const right = createQuery();
    right.patterns = [{ kind: 'text', text: 'b' }, { kind: 'text', text: 'a' }];
    expect(sameQuery(left, right)).toBe(false);
    right.patterns.reverse();
    left.options.codepages = ['GBK', 'UTF-8'];
    right.options.codepages = ['UTF-8', 'GBK'];
    expect(sameQuery(left, right)).toBe(true);
    // The patterns compared on the left can be other than its own.
    expect(sameQuery(left, right, [{ kind: 'text', text: 'a' }])).toBe(false);
  });

  it('restores stored options, keeping defaults for anything invalid', () => {
    expect(restoreOptions(null)).toEqual(defaultOptions());
    expect(restoreOptions({ codepages: ['GBK', 'EBCDIC'], matchCase: true, perFileCap: -3, globalCap: 50 })).toEqual({
      ...defaultOptions(), codepages: ['GBK'], matchCase: true, globalCap: 50,
    });
  });
});

describe('scope of nodes', () => {
  it('limits a search to partitions when every node is one', () => {
    expect(scopeOfNodes([{ nodeId: 'part:2', path: '/系统' }, { nodeId: 'part:0', path: '/EFI' }, { nodeId: 'part:2', path: '/系统' }])).toEqual({
      mode: 'partitions', partitions: ['part:2', 'part:0'], tags: [], tree: [], nameGlob: '', extensions: [], minSize: null, maxSize: null,
    });
  });

  it('limits a search to the nodes themselves otherwise', () => {
    const items = [{ nodeId: 'part:2', path: '/系统' }, { nodeId: 'p2-users', path: '/系统/Users' }];
    expect(scopeOfNodes(items)).toEqual({
      mode: 'tree', partitions: [], tags: [], tree: items, nameGlob: '', extensions: [], minSize: null, maxSize: null,
    });
  });

  it('keeps the whole evidence without nodes', () => {
    expect(scopeOfNodes([]).mode).toBe('image');
  });
});

describe('condition chips', () => {
  it('lists what differs from the defaults and resets each', () => {
    const query = createQuery();
    expect(conditionChips(query)).toEqual([]);
    query.scope.mode = 'partitions';
    query.scope.partitions = ['part:1', 'part:2', 'part:3'];
    query.scope.nameGlob = '*.db';
    query.scope.minSize = 1024 * 1024;
    query.options.codepages = ['UTF-8', 'GBK'];
    query.options.searchDeleted = false;
    query.options.searchEmptySpace = true;
    query.options.globalCap = 1000;
    const chips = conditionChips(query, undefined, key => key.toUpperCase());
    expect(chips.map(chip => chip.label)).toEqual([
      '分区 PART:1 等 3 项', '名称 *.db', '大小 1 MiB 以上', '编码 UTF-8、GBK', '不含已删除', '总上限 1,000',
    ]);
    // Unallocated space is not searched under a file condition: no chip for it.
    expect(chips.find(chip => chip.id === 'emptySpace')).toBeUndefined();
    expect(chips[0].title).toBe('PART:1、PART:2、PART:3');
    for (const chip of chips) resetCondition(query, chip.id);
    expect(conditionChips(query)).toEqual([{ id: 'emptySpace', label: '含未分配空间', section: 'include' }]);
    resetCondition(query, 'emptySpace');
    expect(query).toEqual(createQuery());
  });
});

describe('wording', () => {
  it('words issues with their place', () => {
    expect(patternIssueText({ code: 'regexGroupUnclosed', message: '', start: 11, end: 12 })).toBe('正则第 12 列：分组未闭合');
    expect(patternIssueText({ code: 'hexNotHex', message: '', ordinal: 3, token: '5G' })).toBe('第 3 个字节不是十六进制：5G');
    expect(patternIssueText({ code: 'somethingNew', message: 'as said' })).toBe('as said');
  });

  it('summarizes patterns by preset name', () => {
    expect(querySummary([])).toBe('（空）');
    expect(querySummary([{ kind: 'regex', text: 'x', label: '手机号' }, { kind: 'text', text: 'password' }])).toBe('手机号、password');
    expect(querySummary(['a', 'b', 'c', 'd'].map(text => ({ kind: 'text' as const, text })))).toBe('a、b、c 等 4 个模式');
  });
});
