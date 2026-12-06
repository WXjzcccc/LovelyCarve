<template>
            <div ref="tableWrapRef" class="hits-table-wrap">
              <table class="data-table hits-table" :class="`view-${view}`" :aria-label="view === 'files' ? tr('命中文件') : tr('命中')" :aria-rowcount="hitsTotal">
                <colgroup>
                  <template v-if="view === 'hits'">
                    <col class="name-column" /><col class="path-column" /><col class="offset-column" /><col v-if="showPatternColumn" class="pattern-column" /><col class="context-column" />
                  </template>
                  <template v-else>
                    <col class="name-column" /><col class="path-column" /><col class="size-column" /><col class="count-column" /><col class="context-column" />
                  </template>
                </colgroup>
                <thead>
                  <tr>
                    <th v-for="column in columns" :key="column.id" :class="column.class" :aria-sort="ariaSort(column.sort)">
                      <button v-if="column.sort" type="button" class="th-sort" :disabled="!sortable" @click="emit('sort', column.sort)">
                        <span>{{ column.label }}</span>
                        <ArrowUp v-if="sort.key === column.sort && !sort.desc" :size="12" aria-hidden="true" />
                        <ArrowDown v-else-if="sort.key === column.sort" :size="12" aria-hidden="true" />
                      </button>
                      <template v-else>{{ column.label }}</template>
                    </th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-if="paddingTop > 0" class="virtual-spacer" aria-hidden="true">
                    <td :colspan="columns.length" :style="{ height: `${paddingTop}px` }"></td>
                  </tr>
                  <tr
                    v-for="virtualItem in visibleItems"
                    :key="rowKeyOf(virtualItem.item)"
                    :data-index="virtualItem.index"
                    :class="{ selected: selectedHitSeq === virtualItem.item.hit_seq }"
                    :aria-selected="selectedHitSeq === virtualItem.item.hit_seq"
                    :aria-rowindex="virtualItem.index + 1"
                    :tabindex="virtualItem.index === focusIndex ? 0 : -1"
                    @click="emit('select', virtualItem.item.hit_seq)"
                    @dblclick="activate(virtualItem.item)"
                    @keydown="onRowKeydown($event, virtualItem.item, virtualItem.index)"
                    @contextmenu="onHitContextMenu($event, virtualItem.item)"
                  >
                    <td class="file-name-cell">
                      <span class="file-name-content" :title="virtualItem.item.file_name">
                        <FileNodeIcon :id="virtualItem.item.node_id" :kind="virtualItem.item.source_kind === 'file' ? 'file' : 'unallocated'" :name="virtualItem.item.file_name" :size="16" />
                        <strong>{{ virtualItem.item.file_name }}</strong>
                      </span>
                    </td>
                    <td class="path-cell" :title="pathTitle(virtualItem.item)"><span v-if="virtualItem.item.source_kind !== 'file'" class="ui-badge sm source-badge">{{ sourceKindLabel(virtualItem.item.source_kind, tr) }}</span><span v-else-if="volumeOf(virtualItem.item)" class="hit-volume">{{ volumeOf(virtualItem.item) }}</span><span class="mono">{{ virtualItem.item.file_path || '—' }}</span></td>
                    <template v-if="view === 'hits'">
                      <td class="offset-cell mono">{{ formatHitOffset(virtualItem.item) }}</td>
                      <td v-if="showPatternColumn" class="pattern-cell" :title="virtualItem.item.pattern">
                        <span class="pattern-cell-content">
                          <component :is="hitKindIcon(virtualItem.item.pattern_kind)" :size="12" aria-hidden="true" />
                          <span :class="{ mono: !labelOf(virtualItem.item) && virtualItem.item.pattern_kind !== 'keyword' }">{{ labelOf(virtualItem.item) || virtualItem.item.pattern }}</span>
                        </span>
                      </td>
                    </template>
                    <template v-else>
                      <td class="size-cell mono">{{ formatSearchFileSize(virtualItem.item.file_size) }}</td>
                      <td class="count-cell mono">{{ virtualItem.item.match_count.toLocaleString() }}</td>
                    </template>
                    <td class="context-cell">
                      <div class="context-preview mono" :title="virtualItem.item.context_full">
                        <span class="context-side before"><span class="context-run"><template v-for="(segment, index) in cellContext(virtualItem.item).before" :key="index"><mark v-if="segment.matched">{{ segment.text }}</mark><template v-else>{{ segment.text }}</template></template></span></span>
                        <mark v-if="cellContext(virtualItem.item).match" class="context-anchor">{{ cellContext(virtualItem.item).match }}</mark>
                        <span class="context-side after"><template v-for="(segment, index) in cellContext(virtualItem.item).after" :key="index"><mark v-if="segment.matched">{{ segment.text }}</mark><template v-else>{{ segment.text }}</template></template></span>
                      </div>
                    </td>
                  </tr>
                  <tr v-if="paddingBottom > 0" class="virtual-spacer" aria-hidden="true">
                    <td :colspan="columns.length" :style="{ height: `${paddingBottom}px` }"></td>
                  </tr>
                  <tr v-if="hits.length === 0 && !readError" class="empty-row">
                    <td :colspan="columns.length">
                      <Loader2 v-if="loadingHits || selectedRunning" :size="17" class="spin" />
                      <SearchX v-else :size="18" />
                      <span>{{
                        loadingHits || selectedRunning
                          ? tr("正在等待命中结果…")
                          : narrowed
                            ? tr("没有符合当前过滤条件的记录")
                            : tr("本次搜索没有命中")
                      }}</span>
                      <button v-if="narrowed && !loadingHits && !selectedRunning" class="ui-btn sm" @click="emit('clear-filter')">{{ tr("清除筛选") }}</button>
                    </td>
                  </tr>
                </tbody>
              </table>
              <UiContextMenu
                v-model:open="hitMenu.open"
                :x="hitMenu.x"
                :y="hitMenu.y"
                :entries="hitMenuEntries"
                :label="tr('命中操作')"
                :heading="hitMenu.target?.file_name"
                :subheading="hitMenu.target ? menuSubheading(hitMenu.target) : undefined"
              />
            </div>

</template>
<script setup lang="ts">
import { tr } from '../../../composables/useLocale';

import { computed, nextTick, onScopeDispose, ref, watch } from 'vue';
import { ArrowDown, ArrowUp, ClipboardCopy, Copy, FileSearch, Filter, Hash, Link, Loader2, LocateFixed, PanelBottomOpen, Search, SearchX, TextQuote } from 'lucide-vue-next';
import FileNodeIcon from '../../../components/display/FileNodeIcon.vue';
import UiContextMenu, { type UiContextMenuEntry } from '../../../components/ui/UiContextMenu.vue';
import { copyText } from '../../../composables/clipboard';
import { isContextMenuKey, useContextMenu } from '../../../composables/useContextMenu';
import { useVirtualList } from '../../../composables/useVirtualList';
import type { GlobalSearchHit, GlobalSearchHitSort, GlobalSearchSortKey, SearchPattern } from '../../../lib/ipc/search';
import { formatHitOffset, formatSearchFileSize, hitCellContext, hitMatchText, patternOfHit, sourceKindLabel, type CenteredContext } from '../model/searchResults';
import type { HitView } from '../composables/useSearchHits';
import { hitKindIcon } from './patternIcons';

const ROW_HEIGHT = 36;

const props = defineProps<{
  hits: GlobalSearchHit[]; hitsTotal: number; loadingHits: boolean; selectedRunning: boolean;
  /** Whether filters narrow the hits, for the empty state. */
  narrowed: boolean;
  readError: string; selectedHitSeq: number | null; locating?: boolean; contextKey: string;
  view: HitView;
  /** The search's patterns: the pattern column shows a preset's name. */
  patterns: SearchPattern[];
  sort: GlobalSearchHitSort;
  /** Sorting needs a finished search. */
  sortable: boolean;
  /** How a volume key reads (分区 N): file paths are paths within their volume. */
  volumeLabel?: (key: string) => string;
}>();
/** The volume a file hit lies in, as the file tree names it. */
const volumeOf = (hit: GlobalSearchHit) => (hit.source_kind === 'file' && hit.volume_key && props.volumeLabel ? props.volumeLabel(hit.volume_key) : '');
const pathTitle = (hit: GlobalSearchHit) => {
  if (hit.source_kind !== 'file') return hit.file_path || sourceKindLabel(hit.source_kind, tr);
  const volume = volumeOf(hit);
  return volume && hit.file_path ? `${volume} ${hit.file_path}` : hit.file_path;
};
const emit = defineEmits<{
  select: [sequence: number]; open: [hit: GlobalSearchHit]; 'copy-link': [hit: GlobalSearchHit]; 'load-through': [index: number];
  'clear-filter': []; 'focus-query': []; sort: [key: GlobalSearchSortKey]; 'show-file': [hit: GlobalSearchHit];
  'only-pattern': [hit: GlobalSearchHit]; 'search-text': [text: string];
}>();
const tableWrapRef = ref<HTMLElement | null>(null);
const { visibleItems, paddingTop, paddingBottom, range } = useVirtualList({
  items: computed(() => props.hits), itemHeight: ROW_HEIGHT, containerRef: tableWrapRef,
  overscan: 10, virtualCount: computed(() => props.hitsTotal),
});
const rowKeyOf = (hit: GlobalSearchHit) => `hit:${hit.hit_seq}`;
watch(range, range => emit('load-through', range.end));
let generation = 0;
watch(() => props.contextKey, () => {
  const captured = ++generation;
  void nextTick(() => { if (captured === generation) tableWrapRef.value?.scrollTo({ top: 0 }); });
});
onScopeDispose(() => { generation++; });

/** One pattern needs no column. */
const showPatternColumn = computed(() => props.patterns.length > 1);
interface Column { id: string; label: string; class: string; sort?: GlobalSearchSortKey }
const columns = computed<Column[]>(() => props.view === 'files'
  ? [
    { id: 'name', label: tr('文件'), class: 'name-head', sort: 'name' },
    { id: 'path', label: tr('路径 / 来源'), class: 'path-head', sort: 'path' },
    { id: 'size', label: tr('大小'), class: 'size-head' },
    { id: 'count', label: tr('命中数'), class: 'count-head', sort: 'match_count' },
    { id: 'context', label: tr('首个命中内容'), class: 'context-head' },
  ]
  : [
    { id: 'name', label: tr('文件'), class: 'name-head', sort: 'name' },
    { id: 'path', label: tr('路径 / 来源'), class: 'path-head', sort: 'path' },
    { id: 'offset', label: tr('偏移'), class: 'offset-head', sort: 'offset' },
    ...(showPatternColumn.value ? [{ id: 'pattern', label: tr('模式'), class: 'pattern-head' }] : []),
    { id: 'context', label: tr('命中内容'), class: 'context-head' },
  ]);
function ariaSort(key: GlobalSearchSortKey | undefined) {
  if (!key) return undefined;
  if (props.sort.key !== key) return 'none';
  return props.sort.desc ? 'descending' : 'ascending';
}

// Each hit's context is cut once around its match; hits are immutable rows.
const cut = new WeakMap<GlobalSearchHit, CenteredContext>();
function cellContext(hit: GlobalSearchHit): CenteredContext {
  let context = cut.get(hit);
  if (!context) {
    context = hitCellContext(hit);
    cut.set(hit, context);
  }
  return context;
}
const labelOf = (hit: GlobalSearchHit) => patternOfHit(hit, props.patterns)?.label;

// ── Keyboard ──
// The table is one tab stop: the selected row, else the first, takes the focus; the arrows,
// Page Up / Down and Home / End move the selection.
const selectedIndex = computed(() => props.hits.findIndex(hit => hit.hit_seq === props.selectedHitSeq));
const focusIndex = computed(() => Math.max(0, selectedIndex.value));

/** Scrolls row `index` into view below the sticky header. */
function reveal(index: number) {
  const wrap = tableWrapRef.value;
  if (!wrap) return;
  const header = wrap.querySelector('thead')?.getBoundingClientRect().height ?? 0;
  const top = index * ROW_HEIGHT;
  const bottom = top + ROW_HEIGHT;
  if (top < wrap.scrollTop) wrap.scrollTop = top;
  else if (bottom + header > wrap.scrollTop + wrap.clientHeight) wrap.scrollTop = bottom + header - wrap.clientHeight;
}

function focusRow(index: number) {
  void nextTick(() => tableWrapRef.value?.querySelector<HTMLElement>(`tbody tr[data-index="${index}"]`)?.focus({ preventScroll: true }));
}

function moveTo(index: number) {
  if (!props.hits.length) return;
  const target = Math.max(0, Math.min(index, props.hits.length - 1));
  emit('select', props.hits[target].hit_seq);
  if (target >= props.hits.length - 1) emit('load-through', props.hitsTotal - 1);
  reveal(target);
  focusRow(target);
}

/** Moves the focus from the query bar to the first hit, selecting it. */
function focusFirstRow() {
  if (!props.hits.length) return;
  tableWrapRef.value?.scrollTo({ top: 0 });
  moveTo(0);
}

/** Enter and double-click: a hit opens its source, a file row its hits. */
function activate(hit: GlobalSearchHit) {
  if (props.view === 'files') emit('show-file', hit);
  else emit('open', hit);
}

function onRowKeydown(event: KeyboardEvent, hit: GlobalSearchHit, index: number) {
  if (isContextMenuKey(event)) {
    event.preventDefault();
    openBelow(event.currentTarget as Element, hit);
    return;
  }
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const page = Math.max(1, Math.floor((tableWrapRef.value?.clientHeight ?? ROW_HEIGHT * 10) / ROW_HEIGHT) - 1);
  switch (event.key) {
    case 'ArrowDown': moveTo(index + 1); break;
    case 'ArrowUp':
      if (index === 0) emit('focus-query');
      else moveTo(index - 1);
      break;
    case 'PageDown': moveTo(index + page); break;
    case 'PageUp': moveTo(index - page); break;
    case 'Home': moveTo(0); break;
    case 'End': moveTo(props.hits.length - 1); break;
    case 'Enter': activate(hit); break;
    default: return;
  }
  event.preventDefault();
}

/** Scroll the selected row back into view, as after the detail dock opened below the table. */
function revealSelected() {
  if (selectedIndex.value >= 0) reveal(selectedIndex.value);
}
defineExpose({ revealSelected, focusFirstRow });

// Right-click opens the menu of the hit under the pointer; it leaves the selection and the detail
// dock as they are.
const { menu: hitMenu, openFromEvent, openBelow } = useContextMenu<GlobalSearchHit>();
function onHitContextMenu(event: MouseEvent, hit: GlobalSearchHit) {
  openFromEvent(event, hit);
}
const hexOffset = (offset: number) => `0x${offset.toString(16).toUpperCase()}`;
const menuSubheading = (hit: GlobalSearchHit) => (hit.encoding ? `${hexOffset(hit.file_offset)}  ${hit.encoding}` : hexOffset(hit.file_offset));
const hitMenuEntries = computed<UiContextMenuEntry[]>(() => {
  const hit = hitMenu.target;
  if (!hit) return [];
  const matched = hitMatchText(hit);
  return [
    { id: 'detail', label: tr('查看详情'), icon: PanelBottomOpen, action: () => emit('select', hit.hit_seq) },
    { id: 'open', label: tr('定位源文件'), icon: LocateFixed, hint: props.view === 'hits' ? 'Enter' : undefined, disabled: props.locating, title: tr('定位文件并查看命中字节'), action: () => emit('open', hit) },
    { kind: 'separator' },
    ...(showPatternColumn.value ? [{ id: 'only-pattern', label: tr('只看此模式的命中'), icon: Filter, disabled: !props.sortable, action: () => emit('only-pattern', hit) }] : []),
    { id: 'only-file', label: tr('只看此文件的命中'), icon: FileSearch, hint: props.view === 'files' ? 'Enter' : undefined, disabled: !props.sortable, action: () => emit('show-file', hit) },
    ...(matched ? [{ id: 'search-text', label: tr('用命中的内容搜索'), icon: Search, title: matched, action: () => emit('search-text', matched) }] : []),
    { kind: 'separator' },
    { id: 'copy-name', label: tr('复制名称'), icon: Copy, action: () => void copyText(hit.file_name, tr('{0} 个名称', { 0: 1 })) },
    { id: 'copy-path', label: tr('复制完整路径'), icon: ClipboardCopy, disabled: !hit.file_path, action: () => void copyText(hit.file_path, tr('{0} 条完整路径', { 0: 1 })) },
    { id: 'copy-link', label: tr('复制链接'), icon: Link, action: () => emit('copy-link', hit) },
    { id: 'copy-context', label: tr('复制命中内容'), icon: TextQuote, action: () => void copyText(hit.context_full, tr('命中内容')) },
    { id: 'copy-offset', label: tr('复制偏移'), icon: Hash, action: () => void copyText(hexOffset(hit.file_offset), tr('命中偏移')) },
  ];
});
</script>
<style scoped src="../../../styles/data-table.css"></style>
<style scoped src="../../../styles/analysis-workspace.css"></style>
<style scoped>
/* The context keeps the widest share: the hit view adds offset and pattern, the files view size and count. */
.view-hits .name-column { width: 20%; }
.view-hits .path-column { width: 24%; }
.offset-column { width: 8%; }
.pattern-column { width: 11%; }
.view-files .name-column { width: 22%; }
.view-files .path-column { width: 28%; }
.size-column { width: 8%; }
.count-column { width: 7%; }

.hit-volume {
  margin-right: 6px;
  color: var(--text-secondary);
}

.offset-cell,
.size-cell,
.count-cell {
  color: var(--text-secondary);
  font-size: 12px;
}

.count-cell,
.size-cell,
.count-head,
.size-head {
  text-align: right;
}

.pattern-cell-content {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 100%;
}

.pattern-cell-content > svg {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.pattern-cell-content > span {
  overflow: hidden;
  text-overflow: ellipsis;
}

.pattern-cell-content > span.mono {
  font-size: 11px;
}

.th-sort {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
}

.th-sort:disabled {
  cursor: default;
}

.th-sort:hover:not(:disabled),
th[aria-sort='ascending'] .th-sort,
th[aria-sort='descending'] .th-sort {
  color: var(--text-primary);
}

.th-sort:focus-visible {
  outline: 2px solid var(--primary-color);
  outline-offset: 2px;
  border-radius: var(--radius-sm);
}
</style>
