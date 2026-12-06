<template>
  <form class="ui-toolbar result-toolbar facet-bar" @submit.prevent="emit('apply-keyword')">
    <button
      class="ui-btn ghost icon history-switch"
      type="button"
      :aria-pressed="historyVisible"
      :title="historyVisible ? tr('收起搜索记录') : tr('展开搜索记录')"
      :aria-label="tr('搜索记录')"
      @click="emit('toggle-history')"
    ><PanelLeft :size="15" /></button>
    <div ref="rowRef" class="facet-patterns" role="group" :aria-label="tr('按模式筛选')">
      <button type="button" class="facet-chip" :aria-pressed="patternFilter.length === 0" :disabled="disabled" @click="emit('show-patterns', [], false)">
        <span>{{ tr('全部') }}</span><span class="ui-count">{{ totalHits.toLocaleString() }}</span>
      </button>
      <button
        v-for="(row, index) in patternRows"
        :key="`${row.ref.pattern_kind}:${row.ref.pattern}`"
        data-chip
        type="button"
        class="facet-chip"
        :class="[`kind-${row.pattern.kind}`, { hidden: index >= visibleCount, empty: row.hits === 0 }]"
        :aria-pressed="isShown(row.ref)"
        :disabled="disabled"
        :title="facetTitle(row)"
        @click="emit('show-patterns', [row.ref], $event.ctrlKey || $event.metaKey)"
      >
        <component :is="PATTERN_KIND_ICONS[row.pattern.kind]" :size="12" aria-hidden="true" />
        <span class="facet-chip-text" :class="{ mono: row.pattern.kind !== 'text' && !row.pattern.label }">{{ patternDisplay(row.pattern) }}</span>
        <span :key="row.hits" class="ui-count ui-bump">{{ row.hits.toLocaleString() }}</span>
      </button>
      <button
        ref="moreRef"
        type="button"
        class="facet-more mono"
        :class="{ hidden: visibleCount >= patternRows.length }"
        :aria-expanded="statsOpen"
        :aria-label="tr('另外 {0} 项', { 0: patternRows.length - visibleCount })"
        @click="statsOpen = !statsOpen"
      >+{{ patternRows.length - visibleCount }}</button>
    </div>
    <span v-if="fileFilter && view === 'hits'" class="facet-file" :title="fileFilter.name">
      <span class="facet-file-text">{{ tr('文件 {0}', { 0: fileFilter.name }) }}</span>
      <button type="button" class="ui-icon-btn sm" :title="tr('回到全部文件')" :aria-label="tr('回到全部文件')" :disabled="disabled" @click="emit('clear-file')"><X :size="12" /></button>
    </span>
    <button
      ref="filterButton"
      type="button"
      class="ui-btn"
      :class="{ applied: activeFacets > 0 }"
      :aria-expanded="filterOpen"
      aria-haspopup="dialog"
      :disabled="disabled"
      @click="filterOpen = !filterOpen"
    >
      <ListFilter :size="14" /><span>{{ tr('筛选') }}</span>
      <span v-if="activeFacets" class="ui-count accent">{{ activeFacets }}</span>
    </button>
    <label class="ui-search filter-input" :class="{ applied: keywordApplied }">
      <Filter :size="14" />
      <input
        ref="keywordInput"
        v-model="keywordDraft"
        type="text"
        :placeholder="tr('在结果中筛选内容、文件名或路径，回车应用')"
        :aria-label="tr('筛选搜索结果')"
        :disabled="disabled"
        @keydown.enter.prevent="emit('apply-keyword')"
      />
      <button v-if="keywordApplied || keywordDraft" class="ui-icon-btn sm" type="button" :title="tr('清除筛选')" :aria-label="tr('清除筛选')" :disabled="disabled" @click="emit('clear-keyword')"><X :size="13" /></button>
    </label>
    <div class="ui-seg view-seg" role="radiogroup" :aria-label="tr('结果视图')">
      <button type="button" class="ui-seg-item" role="radio" :aria-checked="view === 'hits'" :disabled="disabled" @click="emit('view', 'hits')"><Rows3 :size="13" />{{ tr('命中') }}</button>
      <button type="button" class="ui-seg-item" role="radio" :aria-checked="view === 'files'" :disabled="disabled" @click="emit('view', 'files')"><Files :size="13" />{{ tr('文件') }}</button>
    </div>
    <label v-if="view === 'files'" class="ui-check">
      <input type="checkbox" :checked="mergeSame" :disabled="disabled" @change="emit('merge', ($event.target as HTMLInputElement).checked)" />
      <span>{{ tr('合并相同内容') }}</span>
    </label>
    <div class="ui-toolbar-actions">
      <button class="ui-btn" type="button" :disabled="exporting || !canExport" @click="emit('export')">
        <Loader2 v-if="exporting" :size="13" class="spin" />
        <Download v-else :size="13" />
        <span>{{ tr('导出') }}</span>
      </button>
    </div>

    <UiPopover v-model:open="statsOpen" :anchor="moreRef" :label="tr('各模式的命中')" :width="460">
      <table class="facet-stats">
        <thead>
          <tr>
            <th>{{ tr('模式') }}</th>
            <th>{{ tr('类型') }}</th>
            <th class="number" :aria-sort="statsByHits ? 'descending' : 'none'">
              <button type="button" class="facet-sort" @click="statsByHits = !statsByHits">{{ tr('命中') }}<ArrowDownWideNarrow v-if="statsByHits" :size="12" /></button>
            </th>
            <th class="number">{{ tr('文件') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in statsRows" :key="`${row.ref.pattern_kind}:${row.ref.pattern}`" :class="{ selected: isShown(row.ref) }" @click="statsOpen = false; emit('show-patterns', [row.ref], false)">
            <td class="facet-stats-pattern" :class="{ mono: row.pattern.kind !== 'text' && !row.pattern.label }" :title="row.pattern.text">{{ patternDisplay(row.pattern) }}</td>
            <td>{{ patternKindLabel(row.pattern.kind, tr) }}</td>
            <td class="number mono">{{ row.hits.toLocaleString() }}</td>
            <td class="number mono">{{ row.files.toLocaleString() }}</td>
          </tr>
        </tbody>
      </table>
    </UiPopover>

    <UiPopover v-model:open="filterOpen" :anchor="filterButton" :label="tr('筛选命中')" :width="320" align="end">
      <div class="facet-panel">
        <section v-for="group in facetGroups" :key="group.name" class="facet-group">
          <h3 class="ui-section-title">{{ group.title }}</h3>
          <label v-for="option in group.options" :key="option.value" class="ui-check facet-option">
            <input type="checkbox" :checked="option.checked" @change="toggleFacet(group.name, option.value)" />
            <span class="facet-option-label" :title="option.label">{{ option.label }}</span>
            <span class="facet-option-count mono">{{ option.hits.toLocaleString() }}</span>
          </label>
        </section>
        <p v-if="facetGroups.length === 0" class="facet-empty">{{ tr('没有可筛选的项') }}</p>
      </div>
    </UiPopover>
  </form>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue';
import { ArrowDownWideNarrow, Download, Files, Filter, ListFilter, Loader2, PanelLeft, Rows3, X } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import UiPopover from '../../../components/ui/UiPopover.vue';
import type { GlobalSearchFacets, GlobalSearchPatternRef, SearchPattern } from '../../../lib/ipc/search';
import { hitPatternKind, patternDisplay, patternKindLabel } from '../model/searchQuery';
import { sourceKindLabel } from '../model/searchResults';
import { useChipOverflow } from '../composables/useChipOverflow';
import type { HitFileFilter, HitView } from '../composables/useSearchHits';
import { PATTERN_KIND_ICONS } from './patternIcons';

type FacetName = 'source_kinds' | 'encodings' | 'volumes';

const props = defineProps<{
  patterns: SearchPattern[];
  facets: GlobalSearchFacets | null;
  /** Hits of the search while no counts are in. */
  recordedHits: number;
  patternFilter: GlobalSearchPatternRef[];
  fileFilter: HitFileFilter | null;
  sourceKindFilter: string[];
  encodingFilter: string[];
  volumeFilter: string[];
  view: HitView;
  mergeSame: boolean;
  keywordApplied: string;
  disabled: boolean;
  exporting: boolean;
  canExport: boolean;
  historyVisible: boolean;
  volumeLabel: (key: string) => string;
}>();
const keywordDraft = defineModel<string>('keyword', { required: true });
const emit = defineEmits<{
  'toggle-history': [];
  'show-patterns': [patterns: GlobalSearchPatternRef[], additive: boolean];
  'clear-file': [];
  facet: [name: FacetName, values: string[]];
  view: [view: HitView];
  merge: [merge: boolean];
  'apply-keyword': [];
  'clear-keyword': [];
  export: [];
}>();

const rowRef = ref<HTMLElement | null>(null);
const moreRef = ref<HTMLElement | null>(null);
const filterButton = ref<HTMLElement | null>(null);
const keywordInput = ref<HTMLInputElement | null>(null);
const statsOpen = ref(false);
const filterOpen = ref(false);
const statsByHits = ref(false);
const { visibleCount, measure } = useChipOverflow(rowRef, moreRef, 1);

interface PatternRow {
  pattern: SearchPattern;
  ref: GlobalSearchPatternRef;
  hits: number;
  files: number;
}

/** Every pattern of the search with its counts; a pattern without hits counts zero. */
const patternRows = computed<PatternRow[]>(() => props.patterns.map(pattern => {
  const ref = { pattern: pattern.text, pattern_kind: hitPatternKind(pattern.kind) };
  const counted = props.facets?.patterns.find(facet => facet.pattern === ref.pattern && facet.pattern_kind === ref.pattern_kind);
  return { pattern, ref, hits: counted?.hits ?? 0, files: counted?.files ?? 0 };
}));
const statsRows = computed(() => (statsByHits.value ? [...patternRows.value].sort((left, right) => right.hits - left.hits) : patternRows.value));
const totalHits = computed(() => props.facets?.total ?? props.recordedHits);
watch(() => patternRows.value.map(row => `${row.ref.pattern}:${row.hits}`).join('\n'), () => void nextTick(measure));

const isShown = (ref: GlobalSearchPatternRef) => props.patternFilter.some(item => item.pattern === ref.pattern && item.pattern_kind === ref.pattern_kind);
const facetTitle = (row: PatternRow) => [row.pattern.label ? `${row.pattern.label}: ${row.pattern.text}` : row.pattern.text, tr('{0} 处命中，{1} 个文件', { 0: row.hits.toLocaleString(), 1: row.files.toLocaleString() })].join('\n');

const facetGroups = computed(() => {
  const facets = props.facets;
  if (!facets) return [];
  const selected: Record<FacetName, string[]> = { source_kinds: props.sourceKindFilter, encodings: props.encodingFilter, volumes: props.volumeFilter };
  const labels: Record<FacetName, (value: string) => string> = {
    source_kinds: value => sourceKindLabel(value, tr),
    encodings: value => value || tr('原始字节'),
    volumes: value => (value ? props.volumeLabel(value) : tr('分区间隙')),
  };
  const groups: { name: FacetName; title: string; values: { value: string; hits: number }[] }[] = [
    { name: 'source_kinds', title: tr('来源'), values: facets.source_kinds },
    { name: 'encodings', title: tr('编码'), values: facets.encodings },
    { name: 'volumes', title: tr('卷'), values: facets.volumes },
  ];
  return groups
    .filter(group => group.values.length > 1 || selected[group.name].length > 0)
    .map(group => ({
      name: group.name,
      title: group.title,
      options: group.values.map(facet => ({ value: facet.value, label: labels[group.name](facet.value), hits: facet.hits, checked: selected[group.name].includes(facet.value) })),
    }));
});
const activeFacets = computed(() => props.sourceKindFilter.length + props.encodingFilter.length + props.volumeFilter.length);

function toggleFacet(name: FacetName, value: string) {
  const current = name === 'source_kinds' ? props.sourceKindFilter : name === 'encodings' ? props.encodingFilter : props.volumeFilter;
  emit('facet', name, current.includes(value) ? current.filter(item => item !== value) : [...current, value]);
}

/** Ctrl+F lands here. */
function focusKeyword() {
  keywordInput.value?.focus();
  keywordInput.value?.select();
}

defineExpose({ focusKeyword });
</script>

<style scoped src="../../../styles/analysis-workspace.css"></style>
<style scoped>
.facet-patterns {
  display: flex;
  flex: 1 1 auto;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  min-width: 120px;
  max-height: 28px;
  overflow: hidden;
}

.facet-chip {
  --facet-tone: var(--primary-color);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 220px;
  height: 26px;
  padding: 0 4px 0 8px;
  border: 1px solid var(--border-color);
  border-radius: 999px;
  background: var(--surface-secondary);
  color: var(--text-primary);
  font-family: var(--font-ui);
  font-size: 12px;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.facet-chip.kind-regex { --facet-tone: var(--chart-4); }
.facet-chip.kind-hex { --facet-tone: var(--chart-2); }

.facet-chip > svg {
  flex-shrink: 0;
  color: color-mix(in srgb, var(--facet-tone) 70%, var(--text-primary));
}

.facet-chip:hover:not(:disabled) {
  background: var(--hover-bg);
}

.facet-chip[aria-pressed='true'] {
  border-color: color-mix(in srgb, var(--facet-tone) 55%, var(--border-color));
  background: color-mix(in srgb, var(--facet-tone) 12%, var(--surface-secondary));
}

.facet-chip.empty:not([aria-pressed='true']) {
  color: var(--text-secondary);
}

.facet-chip:disabled {
  cursor: default;
}

.facet-chip:focus-visible,
.facet-more:focus-visible {
  outline: 2px solid var(--primary-color);
  outline-offset: 1px;
}

.facet-chip.hidden,
.facet-more.hidden {
  display: none;
}

.facet-chip-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.facet-chip-text.mono {
  font-family: var(--font-mono);
  font-size: 11px;
}

.facet-more {
  height: 26px;
  padding: 0 8px;
  border: 1px solid var(--border-color);
  border-radius: 999px;
  background: var(--surface-secondary);
  color: var(--text-secondary);
  font-size: 11px;
  cursor: pointer;
}

.facet-file {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 1;
  min-width: 0;
  max-width: 220px;
  height: 26px;
  padding: 0 2px 0 10px;
  border: 1px solid color-mix(in srgb, var(--primary-color) 45%, var(--border-color));
  border-radius: 999px;
  background: color-mix(in srgb, var(--primary-color) 8%, var(--surface-secondary));
  font-size: 12px;
}

.facet-file-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.facet-bar .filter-input {
  flex: 0 1 280px;
  min-width: 160px;
}

.ui-btn.applied {
  color: var(--primary-color);
}

.view-seg {
  flex-shrink: 0;
}

.facet-stats {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}

.facet-stats th {
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-color);
  color: var(--text-secondary);
  font-weight: 500;
  text-align: left;
}

.facet-stats td {
  max-width: 220px;
  padding: 6px 8px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.facet-stats .number {
  text-align: right;
}

.facet-stats tbody tr {
  cursor: pointer;
}

.facet-stats tbody tr:hover {
  background: var(--hover-bg);
}

.facet-stats tbody tr.selected {
  background: var(--sidebar-active-bg);
  color: var(--primary-color);
}

.facet-stats-pattern.mono {
  font-family: var(--font-mono);
  font-size: 11px;
}

.facet-sort {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
}

.facet-panel {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.facet-group {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.facet-option {
  display: flex;
}

.facet-option-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.facet-option-count {
  flex-shrink: 0;
  color: var(--text-secondary);
  font-size: 11px;
}

.facet-empty {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12px;
}
</style>
