import { joinList, sourceText, type Translator } from '../../../i18n/translate';
import type { NodeId } from '../../../lib/ipc/ids';
import { isIndexedVolumeRoot } from '../../../lib/models/volumeNames';
import type {
  GlobalSearchHistoryEntry,
  GlobalSearchOptions,
  SearchCodePage,
  SearchPattern,
  SearchPatternIssue,
  SearchPatternKind,
} from '../../../lib/ipc/search';

// The query of the global search page as a pure model: its patterns, scope and options, how they
// become the search's IPC options and come back from a search record, how two queries compare,
// and the condition chips the query bar shows for what differs from the defaults. Pattern syntax
// is checked by the backend only (`global_search_check`).

export const CODE_PAGES: readonly SearchCodePage[] = ['ASCII', 'UTF-8', 'UTF-16LE', 'UTF-16BE', 'GBK'];
/** Every encoding except ASCII, which UTF-8 covers. */
export const DEFAULT_CODE_PAGES: readonly SearchCodePage[] = ['UTF-8', 'UTF-16LE', 'UTF-16BE', 'GBK'];
export const DEFAULT_PER_FILE_CAP = 100;
export const DEFAULT_GLOBAL_CAP = 200_000;
export const PATTERN_KINDS: readonly SearchPatternKind[] = ['text', 'regex', 'hex'];

export type ScopeMode = 'image' | 'partitions' | 'tags' | 'tree';

/** A directory or file of a tree scope: searched by its node id, shown by its path. */
export interface TreeScopeItem {
  nodeId: NodeId;
  path: string;
}

/** Where a query searches. A new query starts on the whole evidence without file conditions. */
export interface QueryScope {
  mode: ScopeMode;
  partitions: string[];
  tags: string[];
  tree: TreeScopeItem[];
  nameGlob: string;
  extensions: string[];
  minSize: number | null;
  maxSize: number | null;
}

/** How a query searches. A new query keeps the options of the previous one. */
export interface QueryOptions {
  codepages: SearchCodePage[];
  matchCase: boolean;
  searchDeleted: boolean;
  searchEmptySpace: boolean;
  calcHash: boolean;
  stopAfterFirst: boolean;
  perFileCap: number;
  globalCap: number;
}

export interface SearchQuery {
  patterns: SearchPattern[];
  scope: QueryScope;
  options: QueryOptions;
}

export function defaultScope(): QueryScope {
  return { mode: 'image', partitions: [], tags: [], tree: [], nameGlob: '', extensions: [], minSize: null, maxSize: null };
}

/**
 * The scope of a search limited to some nodes, without file conditions: their volumes when every
 * one is the root of a volume with an index of its own (`part:N`, `lvm:N:M`, `apfs:part:N:I:`),
 * else the nodes themselves, each once.
 */
export function scopeOfNodes(items: readonly TreeScopeItem[]): QueryScope {
  const scope = defaultScope();
  const unique = items.filter((item, index) => items.findIndex(other => other.nodeId === item.nodeId) === index);
  if (unique.length && unique.every(item => isIndexedVolumeRoot(item.nodeId))) {
    scope.mode = 'partitions';
    scope.partitions = unique.map(item => item.nodeId);
  } else if (unique.length) {
    scope.mode = 'tree';
    scope.tree = unique.map(item => ({ nodeId: item.nodeId, path: item.path }));
  }
  return scope;
}

export function defaultOptions(): QueryOptions {
  return {
    codepages: [...DEFAULT_CODE_PAGES],
    matchCase: false,
    searchDeleted: true,
    searchEmptySpace: false,
    calcHash: false,
    stopAfterFirst: false,
    perFileCap: DEFAULT_PER_FILE_CAP,
    globalCap: DEFAULT_GLOBAL_CAP,
  };
}

/** Options as stored between sessions, with anything missing or out of range at its default. */
export function restoreOptions(stored: unknown): QueryOptions {
  const options = defaultOptions();
  if (!stored || typeof stored !== 'object') return options;
  const value = stored as Partial<Record<keyof QueryOptions, unknown>>;
  if (Array.isArray(value.codepages)) {
    const pages = CODE_PAGES.filter(page => (value.codepages as unknown[]).includes(page));
    if (pages.length) options.codepages = pages;
  }
  for (const key of ['matchCase', 'searchDeleted', 'searchEmptySpace', 'calcHash', 'stopAfterFirst'] as const) {
    if (typeof value[key] === 'boolean') options[key] = value[key] as boolean;
  }
  for (const key of ['perFileCap', 'globalCap'] as const) {
    if (isPositiveInteger(value[key])) options[key] = value[key] as number;
  }
  return options;
}

export function createQuery(options: QueryOptions = defaultOptions()): SearchQuery {
  return { patterns: [], scope: defaultScope(), options: { ...options, codepages: [...options.codepages] } };
}

export function cloneQuery(query: SearchQuery): SearchQuery {
  return {
    patterns: query.patterns.map(pattern => ({ ...pattern })),
    scope: {
      ...query.scope,
      partitions: [...query.scope.partitions],
      tags: [...query.scope.tags],
      tree: query.scope.tree.map(item => ({ ...item })),
      extensions: [...query.scope.extensions],
    },
    options: { ...query.options, codepages: [...query.options.codepages] },
  };
}

function isPositiveInteger(value: unknown): boolean {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1;
}

// ── Patterns as text ──

const KIND_PREFIXES: readonly [string, SearchPatternKind][] = [['re:', 'regex'], ['hex:', 'hex'], ['text:', 'text']];

/**
 * One pattern per line of `text`: lines are split at line breaks only (commas stay in the
 * pattern), trimmed, and blank ones dropped. A line starting with `re:`, `hex:` or `text:` has that
 * kind; any other line has `kind`.
 */
export function parsePatternLines(text: string, kind: SearchPatternKind): SearchPattern[] {
  const patterns: SearchPattern[] = [];
  for (const raw of text.split(/\r\n|\r|\n/)) {
    let line = raw.trim();
    let lineKind = kind;
    const prefix = KIND_PREFIXES.find(([marker]) => line.toLowerCase().startsWith(marker));
    if (prefix) {
      line = line.slice(prefix[0].length).trim();
      lineKind = prefix[1];
    }
    if (line) patterns.push({ kind: lineKind, text: line });
  }
  return patterns;
}

/** The patterns one per line, as `parsePatternLines` with kind text reads them back. */
export function formatPatternLines(patterns: readonly SearchPattern[]): string {
  return patterns
    .map(pattern => {
      if (pattern.kind === 'regex') return `re:${pattern.text}`;
      if (pattern.kind === 'hex') return `hex:${pattern.text}`;
      const prefixed = KIND_PREFIXES.some(([marker]) => pattern.text.toLowerCase().startsWith(marker));
      return prefixed ? `text:${pattern.text}` : pattern.text;
    })
    .join('\n');
}

/** Patterns of one kind and text are one pattern; a hex pattern compares by its bytes as written. */
export function patternKey(pattern: Pick<SearchPattern, 'kind' | 'text'>): string {
  const text = pattern.text.trim();
  return `${pattern.kind}\u0000${pattern.kind === 'hex' ? text.toUpperCase().replace(/\s+/g, ' ') : text}`;
}

/** How a pattern is shown: its preset name, else its text. */
export function patternDisplay(pattern: SearchPattern): string {
  return pattern.label || pattern.text;
}

export function patternKindLabel(kind: SearchPatternKind | string, tr: Translator = sourceText): string {
  if (kind === 'regex') return tr('正则');
  if (kind === 'hex') return tr('十六进制');
  return tr('文本');
}

/** The kind a stored hit names its pattern by (`keyword` | `regex` | `hex`). */
export function hitPatternKind(kind: SearchPatternKind): string {
  return kind === 'text' ? 'keyword' : kind;
}

/** What is wrong with a pattern, worded from its issue code as the backend words it. */
export function patternIssueText(issue: SearchPatternIssue, tr: Translator = sourceText): string {
  const column = (issue.start ?? 0) + 1;
  const ordinal = issue.ordinal ?? 0;
  const token = issue.token ?? '';
  const regex = (reason: string) => tr('正则第 {0} 列：{1}', { 0: column, 1: reason });
  switch (issue.code) {
    case 'empty': return tr('模式为空');
    case 'noEncoding': return tr('所选编码都无法表达');
    case 'emptyOnly': return tr('只能匹配空串');
    case 'regexTooLarge': return tr('正则编译后超出大小上限');
    case 'regexGroupUnclosed': return regex(tr('分组未闭合'));
    case 'regexGroupUnopened': return regex(tr('多余的右括号'));
    case 'regexClassUnclosed': return regex(tr('字符类未闭合'));
    case 'regexClassRangeInvalid': return regex(tr('字符范围无效'));
    case 'regexRepetitionMissing': return regex(tr('量词前缺少内容'));
    case 'regexRepetitionCountInvalid': return regex(tr('重复次数无效'));
    case 'regexEscapeUnrecognized': return regex(tr('无法识别的转义'));
    case 'regexEscapeIncomplete': return regex(tr('转义不完整'));
    case 'regexLookAround': return regex(tr('不支持环视'));
    case 'regexBackreference': return regex(tr('不支持反向引用'));
    case 'regexFlagUnrecognized': return regex(tr('无法识别的标志'));
    case 'regexUnicodeClass': return regex(tr('未知的 Unicode 类'));
    case 'regexSyntax': return issue.start === undefined ? tr('正则语法错误') : regex(tr('语法错误'));
    case 'hexNotHex': return tr('第 {0} 个字节不是十六进制：{1}', { 0: ordinal, 1: token });
    case 'hexOddDigits': return tr('第 {0} 个字节只有一位：{1}', { 0: ordinal, 1: token });
    case 'hexUnbalanced': return tr('引号或括号不配对');
    case 'hexEmptyString': return tr('引号里没有内容');
    case 'hexBadJump': return tr('跳转写作 [n] 或 [最少-最多]');
    case 'hexTooFewFixed': return tr('至少需要 2 个确定的字节');
    case 'hexEdgeWildcard': return tr('首尾不能是通配或跳转');
    case 'hexAllZero': return tr('只由 00 和通配组成');
    case 'hexTooLong': return tr('模式太长');
    default: return issue.message;
  }
}

// ── File conditions ──

const SIZE_UNITS: Readonly<Record<string, number>> = { '': 1, b: 1, k: 1024, kb: 1024, kib: 1024, m: 1024 ** 2, mb: 1024 ** 2, mib: 1024 ** 2, g: 1024 ** 3, gb: 1024 ** 3, gib: 1024 ** 3, t: 1024 ** 4, tb: 1024 ** 4, tib: 1024 ** 4 };

/**
 * A size as typed: bytes, or a number with a binary unit (`512K`, `1.5 MiB`, `2g`). `null` for an
 * empty field, `undefined` for one that is not a size.
 */
export function parseSizeInput(text: string): number | null | undefined {
  const value = text.trim();
  if (!value) return null;
  const match = /^(\d+(?:\.\d+)?)\s*([a-z]*)$/i.exec(value);
  if (!match) return undefined;
  const unit = SIZE_UNITS[match[2].toLowerCase()];
  if (unit === undefined) return undefined;
  const bytes = Math.round(Number(match[1]) * unit);
  return Number.isSafeInteger(bytes) ? bytes : undefined;
}

/** A size limit with the largest binary unit that divides it, else in bytes. */
export function formatSizeLimit(bytes: number): string {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let value = bytes;
  let index = 0;
  while (index < units.length - 1 && value >= 1024 && value % 1024 === 0) {
    value /= 1024;
    index += 1;
  }
  return `${value.toLocaleString()} ${units[index]}`;
}

/** Extensions as typed, separated by spaces, commas or 「、」: without dots, lowercased, once each. */
export function parseExtensions(text: string): string[] {
  return [...new Set(
    text.split(/[\s,，、;；]+/).map(extension => extension.trim().replace(/^\*?\.+/, '').toLowerCase()).filter(Boolean),
  )];
}

export function hasFileConditions(scope: QueryScope): boolean {
  return Boolean(scope.nameGlob.trim()) || scope.extensions.length > 0 || scope.minSize !== null || scope.maxSize !== null;
}

/** Unallocated space and partition gaps are searched only for the whole evidence or partitions. */
export function emptySpaceApplies(scope: QueryScope): boolean {
  return (scope.mode === 'image' || scope.mode === 'partitions') && !hasFileConditions(scope);
}

/** What is wrong with the scope and options, by field; `null` where nothing is. */
export function queryFieldErrors(query: SearchQuery, tr: Translator = sourceText) {
  const { scope, options } = query;
  return {
    codepages: options.codepages.length === 0 ? tr('至少选择一种编码') : null,
    perFileCap: isPositiveInteger(options.perFileCap) ? null : tr('每文件上限须为正整数'),
    globalCap: isPositiveInteger(options.globalCap) ? null : tr('总上限须为正整数'),
    size: scope.minSize !== null && scope.maxSize !== null && scope.minSize > scope.maxSize ? tr('大小下限大于上限') : null,
  };
}

// ── IPC options and search records ──

/** The search options of `query`, with `patterns` in place of the query's own. */
export function searchOptionsOf(query: SearchQuery, patterns: readonly SearchPattern[] = query.patterns): GlobalSearchOptions {
  const { scope, options } = query;
  const tree = scope.mode === 'tree' ? scope.tree : [];
  return {
    patterns: patterns.map(pattern => ({ kind: pattern.kind, text: pattern.text, ...(pattern.label ? { label: pattern.label } : {}) })),
    keys: [],
    regexes: [],
    codepages: CODE_PAGES.filter(page => options.codepages.includes(page)),
    match_case: options.matchCase,
    search_deleted: options.searchDeleted,
    search_empty_space: options.searchEmptySpace && emptySpaceApplies(scope),
    calc_hash: options.calcHash,
    scope: {
      partitions: scope.mode === 'partitions' ? [...scope.partitions] : [],
      tags: scope.mode === 'tags' ? [...scope.tags] : [],
      tree_nodes: tree.map(item => item.nodeId),
      tree_paths: tree.map(item => item.path),
      name_glob: scope.nameGlob.trim() || null,
      extensions: [...scope.extensions],
      min_size: scope.minSize,
      max_size: scope.maxSize,
    },
    per_file_cap: options.perFileCap,
    stop_after_first: options.stopAfterFirst,
    global_cap: options.globalCap,
  };
}

interface RecordScope {
  partitions?: unknown;
  tags?: unknown;
  treeNodes?: unknown;
  tree_nodes?: unknown;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
}

/** The query a search record ran. */
export function queryOfRecord(entry: GlobalSearchHistoryEntry): SearchQuery {
  let stored: RecordScope = {};
  try {
    const parsed: unknown = JSON.parse(entry.scope_json || '{}');
    if (parsed && typeof parsed === 'object') stored = parsed as RecordScope;
  } catch {
    stored = {};
  }
  const partitions = stringList(stored.partitions);
  const tags = stringList(stored.tags);
  const nodes = stringList(stored.treeNodes ?? stored.tree_nodes);
  const paths = entry.tree_paths ?? [];
  const files = entry.file_conditions ?? {};
  const mode: ScopeMode = nodes.length ? 'tree' : tags.length ? 'tags' : partitions.length ? 'partitions' : 'image';
  const codepages = CODE_PAGES.filter(page => entry.codepages.includes(page));
  return {
    patterns: entry.patterns.map(pattern => ({ ...pattern })),
    scope: {
      mode,
      partitions,
      tags,
      tree: nodes.map((nodeId, index) => ({ nodeId, path: paths[index] || nodeId })),
      nameGlob: files.name_glob ?? '',
      extensions: [...(files.extensions ?? [])],
      minSize: files.min_size ?? null,
      maxSize: files.max_size ?? null,
    },
    options: {
      // An empty list searched every encoding.
      codepages: codepages.length ? codepages : [...CODE_PAGES],
      matchCase: entry.match_case,
      searchDeleted: entry.search_deleted,
      searchEmptySpace: entry.search_empty_space,
      calcHash: entry.calc_hash,
      stopAfterFirst: entry.stop_after_first ?? false,
      perFileCap: entry.per_file_cap ?? DEFAULT_PER_FILE_CAP,
      globalCap: entry.global_cap ?? DEFAULT_GLOBAL_CAP,
    },
  };
}

/** What a search of `query` runs on, in a form two equal searches share. */
function effective(query: SearchQuery, patterns: readonly SearchPattern[]): unknown {
  const options = searchOptionsOf(query, patterns);
  const sorted = (list: readonly string[]) => [...list].sort();
  return {
    patterns: options.patterns.map(pattern => patternKey(pattern)),
    codepages: options.codepages,
    flags: [options.match_case, options.search_deleted, options.search_empty_space, options.calc_hash, options.stop_after_first],
    caps: [options.per_file_cap, options.global_cap],
    partitions: sorted(options.scope.partitions),
    tags: sorted(options.scope.tags),
    tree: sorted(options.scope.tree_nodes),
    files: [options.scope.name_glob ?? '', sorted(options.scope.extensions ?? []), options.scope.min_size ?? null, options.scope.max_size ?? null],
  };
}

/** Whether two queries run the same search: preset names and display paths aside. */
export function sameQuery(left: SearchQuery, right: SearchQuery, leftPatterns: readonly SearchPattern[] = left.patterns): boolean {
  return JSON.stringify(effective(left, leftPatterns)) === JSON.stringify(effective(right, right.patterns));
}

// ── Condition chips ──

export type ConditionId =
  | 'partitions' | 'tags' | 'tree' | 'name' | 'extensions' | 'size' | 'codepages' | 'matchCase'
  | 'deleted' | 'emptySpace' | 'stopAfterFirst' | 'calcHash' | 'perFileCap' | 'globalCap';

/** Where a condition is set in the scope and options panel. */
export type ConditionSection = 'scope' | 'files' | 'codepages' | 'include' | 'results' | 'caps';

export interface ConditionChip {
  id: ConditionId;
  label: string;
  /** The whole value, when the label shortens it. */
  title?: string;
  section: ConditionSection;
}

function shortList(items: readonly string[], tr: Translator): { text: string; title?: string } {
  if (items.length <= 2) return { text: joinList(items, tr) };
  return { text: tr('{0} 等 {1} 项', { 0: items[0], 1: items.length }), title: joinList(items, tr) };
}

/** A chip for every setting that differs from its default, in the order the panel lists them. */
export function conditionChips(
  query: SearchQuery,
  tr: Translator = sourceText,
  partitionLabel: (key: string) => string = key => key,
): ConditionChip[] {
  const { scope, options } = query;
  const chips: ConditionChip[] = [];
  const add = (id: ConditionId, section: ConditionSection, label: string, title?: string) =>
    chips.push(title ? { id, label, title, section } : { id, label, section });
  if (scope.mode === 'partitions' && scope.partitions.length) {
    const list = shortList(scope.partitions.map(partitionLabel), tr);
    add('partitions', 'scope', tr('分区 {0}', { 0: list.text }), list.title);
  }
  if (scope.mode === 'tags' && scope.tags.length) {
    const list = shortList(scope.tags.map(tag => tr(tag)), tr);
    add('tags', 'scope', tr('标签 {0}', { 0: list.text }), list.title);
  }
  if (scope.mode === 'tree' && scope.tree.length) {
    const list = shortList(scope.tree.map(item => item.path), tr);
    add('tree', 'scope', tr('目录 {0}', { 0: list.text }), list.title);
  }
  if (scope.nameGlob.trim()) add('name', 'files', tr('名称 {0}', { 0: scope.nameGlob.trim() }));
  if (scope.extensions.length) add('extensions', 'files', tr('扩展名 {0}', { 0: joinList(scope.extensions, tr) }));
  if (scope.minSize !== null || scope.maxSize !== null) {
    const label = scope.minSize !== null && scope.maxSize !== null
      ? tr('大小 {0}–{1}', { 0: formatSizeLimit(scope.minSize), 1: formatSizeLimit(scope.maxSize) })
      : scope.minSize !== null
        ? tr('大小 {0} 以上', { 0: formatSizeLimit(scope.minSize) })
        : tr('大小 {0} 以下', { 0: formatSizeLimit(scope.maxSize ?? 0) });
    add('size', 'files', label);
  }
  const pages = CODE_PAGES.filter(page => options.codepages.includes(page));
  const defaults = CODE_PAGES.filter(page => DEFAULT_CODE_PAGES.includes(page));
  if (pages.join() !== defaults.join()) add('codepages', 'codepages', tr('编码 {0}', { 0: joinList(pages, tr) }));
  if (options.matchCase) add('matchCase', 'codepages', tr('区分大小写'));
  if (!options.searchDeleted) add('deleted', 'include', tr('不含已删除'));
  if (options.searchEmptySpace && emptySpaceApplies(scope)) add('emptySpace', 'include', tr('含未分配空间'));
  if (options.stopAfterFirst) add('stopAfterFirst', 'results', tr('每文件首个命中'));
  if (options.calcHash) add('calcHash', 'results', tr('计算哈希'));
  if (options.perFileCap !== DEFAULT_PER_FILE_CAP) add('perFileCap', 'caps', tr('每文件上限 {0}', { 0: options.perFileCap.toLocaleString() }));
  if (options.globalCap !== DEFAULT_GLOBAL_CAP) add('globalCap', 'caps', tr('总上限 {0}', { 0: options.globalCap.toLocaleString() }));
  return chips;
}

/** Puts the setting of a condition chip back to its default. */
export function resetCondition(query: SearchQuery, id: ConditionId): void {
  const { scope, options } = query;
  const defaults = defaultOptions();
  switch (id) {
    case 'partitions': scope.partitions = []; scope.mode = 'image'; break;
    case 'tags': scope.tags = []; scope.mode = 'image'; break;
    case 'tree': scope.tree = []; scope.mode = 'image'; break;
    case 'name': scope.nameGlob = ''; break;
    case 'extensions': scope.extensions = []; break;
    case 'size': scope.minSize = null; scope.maxSize = null; break;
    case 'codepages': options.codepages = [...defaults.codepages]; break;
    case 'matchCase': options.matchCase = defaults.matchCase; break;
    case 'deleted': options.searchDeleted = defaults.searchDeleted; break;
    case 'emptySpace': options.searchEmptySpace = defaults.searchEmptySpace; break;
    case 'stopAfterFirst': options.stopAfterFirst = defaults.stopAfterFirst; break;
    case 'calcHash': options.calcHash = defaults.calcHash; break;
    case 'perFileCap': options.perFileCap = defaults.perFileCap; break;
    case 'globalCap': options.globalCap = defaults.globalCap; break;
  }
}

/** How the history list names a search: its patterns, preset names first-hand. */
export function querySummary(patterns: readonly SearchPattern[], tr: Translator = sourceText): string {
  if (!patterns.length) return tr('（空）');
  const shown = patterns.slice(0, 3).map(patternDisplay);
  const text = joinList(shown, tr);
  return patterns.length > 3 ? tr('{0} 等 {1} 个模式', { 0: text, 1: patterns.length }) : text;
}
