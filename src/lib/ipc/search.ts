// Global search IPC for background search tasks and persisted hits. The wire contract mirrors
// `commands/global_search.rs` and `core/global_search_store.rs` with plain snake_case fields passed
// through unchanged, like `FsNode` in `fs.ts` and `fs_tree.rs`.
//
// `globalSearchStart` registers a background task, cancellable with `taskCancel`, and records the
// task row immediately. Hits are persisted as the scan runs. The frontend pages through them with
// `globalSearchHitsPage`, polling incrementally with `afterSeq`. Progress arrives on
// `global-search-progress`. The task list is also the search history and includes running searches.
// Deleting a task deletes the whole search. `globalSearchHash` fills in the MD5 of the hit files of a
// finished search for hash deduplication and stores it for the file list too.
import { invokeCmd } from './client';
import { onEvent, type UnlistenFn } from './events';
import type { UnreadableDirectories } from './fs/types';
import type { ImageId, NodeId, VolumeKey } from './ids';

/** Code pages. An empty array searches all encodings supported by the backend. */
export type SearchCodePage = 'ASCII' | 'UTF-8' | 'UTF-16LE' | 'UTF-16BE' | 'GBK';

/** Search scope. Empty fields search the entire image. */
export interface GlobalSearchScope {
  /** Volume keys (`part:N`, with `lvm:N:M` also supported by the backend). */
  partitions: string[];
  /** Selected tag values. */
  tags: string[];
  /**
   * Selected tree nodes. A directory selects its subtree and a file selects only that file.
   */
  tree_nodes: string[];
  /** How the tree nodes are shown, in the same order; kept with the search record. */
  tree_paths?: string[];
  /**
   * File conditions on top of any scope, meant as the file query means them: a case-insensitive
   * glob over the whole file name (`*`, `?`, `[abc]`, `[^abc]`), extensions and a size range in
   * bytes. With any of them, unallocated space and partition gaps are not searched.
   */
  name_glob?: string | null;
  extensions?: string[];
  min_size?: number | null;
  max_size?: number | null;
}

/** The file conditions of a search record's scope. */
export interface GlobalSearchFileConditions {
  name_glob?: string;
  extensions?: string[];
  min_size?: number;
  max_size?: number;
}

/** What a pattern is: text in every selected encoding, a regular expression, or hex bytes. */
export type SearchPatternKind = 'text' | 'regex' | 'hex';

/** One pattern of a search, corresponding to the backend's `SearchPattern`. */
export interface SearchPattern {
  kind: SearchPatternKind;
  text: string;
  /** The preset the pattern came from. */
  label?: string;
}

/** Parameters for one global search, corresponding to the backend's `GlobalSearchOptions`. */
export interface GlobalSearchOptions {
  /** The patterns in order. `keys` and `regexes` are merged after them. */
  patterns: SearchPattern[];
  keys: string[];
  regexes: string[];
  codepages: SearchCodePage[];
  match_case: boolean;
  search_deleted: boolean;
  search_empty_space: boolean;
  calc_hash: boolean;
  scope: GlobalSearchScope;
  per_file_cap: number;
  stop_after_first: boolean;
  global_cap: number;
}

/** Summary returned by `global_search_start`, with status `success` or `cancelled`. */
export interface GlobalSearchSummary {
  search_id: string;
  status: string;
  keyword_list: string[];
  regex_list: string[];
  /** Every pattern of the search, in order. */
  patterns: SearchPattern[];
  codepages: string[];
  matched_file_count: number;
  total_matches: number;
  record_count: number;
  elapsed_ms: number;
  files_scanned: number;
  files_total: number;
  /** Bytes read from the sources. */
  bytes_scanned: number;
  /** Unreadable files and directories. */
  read_errors: number;
  /** Those directories. */
  unreadable?: UnreadableDirectories;
  /** The volumes in scope without a complete index, whose files were not all searched. */
  unindexed?: VolumeKey[];
  truncated: boolean;
}

/**
 * A single hit in the backend's `GlobalSearchHit` wire shape, with snake_case fields passed
 * through unchanged.
 */
export interface GlobalSearchHit {
  hit_seq: number;
  node_id: NodeId;
  volume_key: VolumeKey;
  file_path: string;
  file_name: string;
  file_size: number;
  /** Byte offset of the hit in its source. */
  file_offset: number;
  match_len: number;
  encoding: string;
  pattern: string;
  /** 'keyword' | 'regex' | 'hex'。 */
  pattern_kind: string;
  match_count: number;
  context_preview: string;
  context_full: string;
  md5: string;
  sha256: string;
  /** 'file' | 'unallocated' | 'diskgap'。 */
  source_kind: string;
  /**
   * Where the match lies in `context_full`: its first character and its length in characters
   * (code points). Absent for hits of an earlier version or a match past the stored context.
   */
  match_start?: number;
  match_chars?: number;
}

/** Task or history entry, corresponding to the backend's `GlobalSearchMeta`. */
export interface GlobalSearchHistoryEntry {
  search_id: string;
  image_id: ImageId;
  keywords: string[];
  regexes: string[];
  codepages: string[];
  match_case: boolean;
  search_deleted: boolean;
  search_empty_space: boolean;
  calc_hash: boolean;
  scope_json: string;
  /** running | success | cancelled | failed。 */
  status: string;
  error: string | null;
  started_ms: number;
  finished_ms: number | null;
  files_total: number;
  files_scanned: number;
  matched_file_count: number;
  total_matches: number;
  record_count: number;
  read_errors: number;
  truncated: boolean;
  /** The volumes in scope that had no complete index. */
  unindexed?: VolumeKey[];
  /** Every pattern of the search, in order. */
  patterns: SearchPattern[];
  /** Hits kept per file and in all, and whether a file keeps its first hit only. */
  per_file_cap: number;
  global_cap: number;
  stop_after_first: boolean;
  /** How the tree-node scope is shown, in the order of its nodes. */
  tree_paths: string[];
  file_conditions: GlobalSearchFileConditions;
  /**
   * Equal for searches of the same query. A search that runs through replaces the finished,
   * unpinned searches of its key.
   */
  query_key: string;
  /** Kept whatever the number of searches, and not replaced by a later run of its query. */
  pinned: boolean;
  /** Bytes read from the sources; 0 while running. */
  bytes_scanned: number;
}

/**
 * What is wrong with a pattern. `code` names the problem for the interface to word; `message`
 * says it in English. Offsets count characters of the pattern as given.
 */
export interface SearchPatternIssue {
  code: string;
  message: string;
  start?: number;
  end?: number;
  /** The 1-based byte of a hex pattern the problem is in. */
  ordinal?: number;
  /** The characters in error. */
  token?: string;
}

/** The check of one pattern, corresponding to the backend's `PatternCheck`. */
export interface SearchPatternCheck {
  kind: SearchPatternKind;
  text: string;
  normalized: string;
  valid: boolean;
  issue?: SearchPatternIssue;
  /** Encodings the pattern is searched in; empty for raw bytes. */
  encodings: SearchCodePage[];
  /** Another kind the pattern is probably meant as. */
  suggestion?: SearchPatternKind;
}

/**
 * One match of a sample probe: the pattern's place in the order `globalSearchCheck` takes, the
 * characters it covers (code points, end exclusive) and the encodings it was found in.
 */
export interface SearchProbeMatch {
  pattern: number;
  start: number;
  end: number;
  encodings: SearchCodePage[];
}

/** Result of `global_search_probe`: matches in sample order, cut after 1000. */
export interface SearchProbeResult {
  matches: SearchProbeMatch[];
  truncated: boolean;
}

/**
 * Deduplication key for paginated hits. A hit whose file has no digest yet stays in its file's
 * group under `md5` and `sha256`.
 */
export type GlobalSearchDistinct = 'none' | 'file' | 'md5' | 'sha256';

/** Result of `global_search_hash`, the MD5 pass over a finished search's hit files. */
export interface GlobalSearchHashSummary {
  search_id: string;
  /** `success` | `cancelled`. */
  status: string;
  /** Hit files without an MD5 when the pass began. */
  files: number;
  /** Files whose MD5 the file list already held. */
  reused: number;
  /** Files read and hashed now. */
  hashed: number;
  /** Files that could not be read. */
  failed: number;
  /** Files whose read met unreadable sectors filled with zeroes; no digest is stored for them. */
  read_faults: number;
}

/** A pattern as hits name it: its text and `keyword` | `regex` | `hex`. */
export interface GlobalSearchPatternRef {
  pattern: string;
  pattern_kind: string;
}

/**
 * Narrows pages and exports. Each list keeps the hits with one of its values, an empty list keeps
 * every hit, and a hit must pass every list.
 */
export interface GlobalSearchHitFilter {
  patterns?: GlobalSearchPatternRef[];
  nodes?: NodeId[];
  /** 'file' | 'unallocated' | 'diskgap'. */
  source_kinds?: string[];
  /** Encoding labels; the empty label is raw bytes. */
  encodings?: string[];
  /** Volume keys; the empty key is a partition gap. */
  volumes?: string[];
}

/** What hits sort by: the file name or path (without case), the offset, or the source's hits. */
export type GlobalSearchSortKey = 'name' | 'path' | 'offset' | 'match_count';

/** Scan order without a key. Hits with equal keys stay in scan order, in either direction. */
export interface GlobalSearchHitSort {
  key?: GlobalSearchSortKey | null;
  desc?: boolean;
}

/** One value and its hits. */
export interface GlobalSearchValueFacet {
  value: string;
  hits: number;
}

/** A pattern, its stored hits and the files they are in. */
export interface GlobalSearchPatternFacet {
  pattern: string;
  pattern_kind: string;
  hits: number;
  files: number;
}

/** Hit counts of a search, corresponding to the backend's `GlobalSearchFacets`. */
export interface GlobalSearchFacets {
  search_id: string;
  total: number;
  patterns: GlobalSearchPatternFacet[];
  source_kinds: GlobalSearchValueFacet[];
  encodings: GlobalSearchValueFacet[];
  volumes: GlobalSearchValueFacet[];
}

/** Page of hits. `total` counts all hits under the same filters and deduplication. */
export interface GlobalSearchPage {
  search_id: string;
  items: GlobalSearchHit[];
  total: number;
}

/** Payload of the `global-search-progress` event. */
export interface GlobalSearchProgress {
  search_id: string;
  image_id: ImageId;
  files_done: number;
  files_total: number;
  hits: number;
  matched_files: number;
  /** Bytes read so far. */
  bytes: number;
}

/** Result of `global_search_export`, which exports hits as CSV. */
export interface GlobalSearchExportResult {
  output_path: string;
  record_count: number;
}

/**
 * Start a global search. The caller creates `searchId` for filtering progress events and
 * cancelling the task. The command returns a summary when the scan ends, including partial results
 * with `status=cancelled` if stopped. Cancel with `taskCancel({ taskId: searchId })`.
 */
export function globalSearchStart(args: {
  imageId: ImageId;
  searchId: string;
  options: GlobalSearchOptions;
}): Promise<GlobalSearchSummary> {
  return invokeCmd<GlobalSearchSummary>('global_search_start', args);
}

/**
 * Check the patterns of a search before it starts, one result per pattern in the order given
 * (`patterns`, then `keys`, then `regexes`). `globalSearchStart` refuses what this marks
 * invalid.
 */
export function globalSearchCheck(args: { options: GlobalSearchOptions }): Promise<SearchPatternCheck[]> {
  return invokeCmd<SearchPatternCheck[]>('global_search_check', args);
}

/**
 * Match the patterns of a search on a sample text written in each selected encoding that can
 * write it, with the matchers the scan uses. Patterns that cannot be searched are left out; the
 * backend refuses a sample over 64 KiB of UTF-8.
 */
export function globalSearchProbe(args: {
  options: GlobalSearchOptions;
  sample: string;
}): Promise<SearchProbeResult> {
  return invokeCmd<SearchProbeResult>('global_search_probe', args);
}

/**
 * Page through hits using server-side filtering, deduplication, sorting and incremental polling.
 * With the `afterSeq` cursor, return only new hits whose `hit_seq` exceeds it.
 */
export function globalSearchHitsPage(args: {
  imageId: ImageId;
  searchId: string;
  skip?: number;
  limit?: number;
  keyword?: string;
  distinct?: GlobalSearchDistinct;
  afterSeq?: number;
  filter?: GlobalSearchHitFilter;
  sort?: GlobalSearchHitSort;
}): Promise<GlobalSearchPage> {
  return invokeCmd<GlobalSearchPage>('global_search_hits_page', args);
}

/**
 * Hit counts of a search by pattern (with the files each pattern is in), source kind, encoding and
 * volume. The search may still be running.
 */
export function globalSearchFacets(args: {
  imageId: ImageId;
  searchId: string;
}): Promise<GlobalSearchFacets> {
  return invokeCmd<GlobalSearchFacets>('global_search_facets', args);
}

/**
 * Pin or unpin a search. A pinned search is kept whatever the number of searches and is not
 * replaced by a later run of the same query. Resolves to whether the search exists.
 */
export function globalSearchHistoryPin(args: {
  imageId: ImageId;
  searchId: string;
  pinned: boolean;
}): Promise<boolean> {
  return invokeCmd<boolean>('global_search_history_pin', args);
}

/** Task list, also used as history, including tasks still running. Newest first. */
export function globalSearchHistoryList(args: {
  imageId: ImageId;
  limit?: number;
}): Promise<GlobalSearchHistoryEntry[]> {
  return invokeCmd<GlobalSearchHistoryEntry[]>('global_search_history_list', args);
}

/** Delete an entire search. Cancel a running search before deleting its task and all hits. */
export function globalSearchHistoryDelete(args: {
  imageId: ImageId;
  searchId: string;
}): Promise<boolean> {
  return invokeCmd<boolean>('global_search_history_delete', args);
}

/** Export hits as CSV using the same filters, deduplication and order as the table. */
export function globalSearchExport(args: {
  imageId: ImageId;
  searchId: string;
  destination: string;
  keyword?: string;
  distinct?: GlobalSearchDistinct;
  filter?: GlobalSearchHitFilter;
  sort?: GlobalSearchHitSort;
}): Promise<GlobalSearchExportResult> {
  return invokeCmd<GlobalSearchExportResult>('global_search_export', args);
}

/** Task id of a search's MD5 pass, mirroring `commands::search::global_search::hash_task_id`. */
export function globalSearchHashTaskId(searchId: string): string {
  return `search-hash:${searchId}`;
}

/**
 * Compute the MD5 of every file a finished search hit that has none yet, so `distinct: 'md5'`
 * groups identical files. MD5 values the file list already holds are reused; new ones are saved for
 * the file list too. Runs as task `globalSearchHashTaskId(searchId)`, reporting files done and in
 * all on `task-progress`; cancel it with `taskCancel`. Resolves when the pass ends, with
 * `status=cancelled` after a cancellation, and rejects while the search or the same pass runs.
 */
export function globalSearchHash(args: {
  imageId: ImageId;
  searchId: string;
}): Promise<GlobalSearchHashSummary> {
  return invokeCmd<GlobalSearchHashSummary>('global_search_hash', args);
}

/** A named group of patterns: built-in (read-only) or the user's, from `search_preset_list`. */
export interface SearchPreset {
  /** A built-in's name on the command line (`grep --preset`); a user preset's generated id. */
  id: string;
  name: string;
  group: string;
  patterns: SearchPattern[];
  builtin: boolean;
}

/** A word list's text and the encoding it was read in. */
export interface SearchWordList {
  text: string;
  encoding: string;
}

/** Every preset: the built-in ones, then the user's, kept in the application data directory. */
export function searchPresetList(): Promise<SearchPreset[]> {
  return invokeCmd<SearchPreset[]>('search_preset_list');
}

/**
 * Save a user preset: a new one without an id, else the one with its id. The name is trimmed and
 * required and the patterns normalized; a built-in preset is refused.
 */
export function searchPresetSave(args: { preset: SearchPreset }): Promise<SearchPreset> {
  return invokeCmd<SearchPreset>('search_preset_save', args);
}

/** Delete a user preset; resolves to whether it was there. */
export function searchPresetDelete(args: { id: string }): Promise<boolean> {
  return invokeCmd<boolean>('search_preset_delete', args);
}

/** Add the presets of a JSON file as new user presets. */
export function searchPresetImport(args: { source: string }): Promise<SearchPreset[]> {
  return invokeCmd<SearchPreset[]>('search_preset_import', args);
}

/** Write the presets `ids` names to a new JSON file; resolves to how many. */
export function searchPresetExport(args: { destination: string; ids: string[] }): Promise<number> {
  return invokeCmd<number>('search_preset_export', args);
}

/** Read a word list, decoded by its byte order mark, else as UTF-8 when valid, else as GBK. */
export function searchWordListRead(args: { path: string }): Promise<SearchWordList> {
  return invokeCmd<SearchWordList>('search_word_list_read', args);
}

/** Subscribe to `global-search-progress` events and filter by `search_id` in the callback. */
export function onGlobalSearchProgress(
  handler: Parameters<typeof onEvent<GlobalSearchProgress>>[1],
): Promise<UnlistenFn> {
  return onEvent<GlobalSearchProgress>('global-search-progress', handler);
}
