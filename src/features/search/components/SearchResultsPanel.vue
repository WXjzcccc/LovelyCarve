<template>
  <section class="global-search-panel search-page" :aria-label="tr('全局搜索')" @keydown="onPageKeydown">
    <!-- The query stays at the top of the page: change one thing and search again. -->
    <SearchQueryBar
      ref="queryBar"
      :image-id="imageId"
      :search="search"
      :presets="presets"
      :running="selectedRunning"
      :stopping="cancelling"
      :progress-percent="progressPercent"
      :volumes="volumes.volumes.value"
      :volumes-loading="volumes.loading.value"
      :volume-label="volumes.labelOf"
      @focus-results="hitTable?.focusFirstRow()"
      @open-scope="volumes.ensure()"
    />
    <div class="search-body">
      <!--
        Search history groups tasks under evidence items and sorts running tasks first. Deleting a
        task deletes its search and hits.
      -->
      <UiTransition kind="horizontal"><SearchHistoryList v-show="historyVisible" :tasks="tasks" :loading-tasks="loadingTasks" :history-error="historyError"
        :selected-search-id="selectedSearchId" :deleting-task-id="deletingTaskId" :progress="runningProgress"
        @close="historyVisible = false" @select="selectTask" @delete="deleteTask" @rerun="rerunTask" @load="loadTask"
        @copy="copyQuery" @pin="history.togglePin" @export="exportTask" /></UiTransition>

      <!-- The right panel shows hit rows with server-side paging, filters, and deduplication. -->
      <div class="result-pane">
        <div v-if="historyError && selectedTask" class="ui-alert danger result-read-error" role="alert"><CircleAlert :size="14" /><span>{{ tr("读取搜索记录失败：{0}", { 0: historyError }) }}</span><button class="ui-btn sm" :disabled="loadingTasks" @click="history.refreshTasks()">{{ tr("重试") }}</button></div>
        <template v-if="selectedTask">
          <SearchFacetBar
            ref="facetBar"
            v-model:keyword="filterKeywordDraft"
            :patterns="selectedTask.patterns"
            :facets="facets.facets.value"
            :recorded-hits="selectedTask.record_count"
            :pattern-filter="patternFilter"
            :file-filter="fileFilter"
            :source-kind-filter="sourceKindFilter"
            :encoding-filter="encodingFilter"
            :volume-filter="volumeFilter"
            :view="view"
            :merge-same="mergeSame"
            :keyword-applied="filterKeyword"
            :disabled="selectedRunning || loadingHits"
            :exporting="exporting"
            :can-export="hits.length > 0"
            :history-visible="historyVisible"
            :volume-label="volumes.labelOf"
            @toggle-history="historyVisible = !historyVisible"
            @show-patterns="query.showPatterns"
            @clear-file="query.clearFile"
            @facet="query.setFacetFilter"
            @view="query.setView"
            @merge="changeMerge"
            @apply-keyword="applyFilters"
            @clear-keyword="clearResultFilter"
            @export="exportResults"
          />

          <!--
            Status strips and the table fill the page; the selected hit's details open below the
            table, and the status bar stays at the foot of the page.
          -->
          <div class="result-body dock-bottom">
            <div class="result-main">
              <div v-if="hitsError" class="ui-alert danger result-read-error" role="alert">
                <CircleAlert :size="14" /><span>{{ tr("读取搜索结果失败：{0}", { 0: hitsError }) }}</span>
                <button class="ui-btn sm" @click="retryHits">{{ tr("重试") }}</button>
              </div>
              <SearchTaskFeedback :selected-task="selectedTask" :hash-run="hashRun" :hash-outcome="mergeSame ? hashOutcome : null" @cancel-hash="cancelHash" />
              <SearchHitTable ref="hitTable" :hits="hits" :hits-total="hitsTotal" :loading-hits="loadingHits" :selected-running="selectedRunning"
                :narrowed="narrowed" :read-error="hitsError" :selected-hit-seq="selectedHitSeq" :locating="locating" :context-key="`${imageId}:${selectedSearchId}`"
                :view="view" :patterns="selectedTask.patterns" :sort="sort" :sortable="!selectedRunning && !loadingHits" :volume-label="volumes.labelOf"
                @select="selectedHitSeq = $event" @open="openHit" @copy-link="copyHitLink" @load-through="ensureHitsThrough" @clear-filter="clearAllFilters"
                @focus-query="queryBar?.focusInput()" @sort="query.toggleSort" @show-file="query.showFile" @only-pattern="onlyPattern"
                @search-text="searchText" />
            </div>
            <UiTransition kind="collapse" @after-enter="hitTable?.revealSelected()"><SearchHitDetail v-if="selectedHit" :hit="selectedHit" :patterns="selectedTask.patterns" :locating="locating" @open="openHit" @close="selectedHitSeq = null" /></UiTransition>
          </div>
          <SearchResultsFooter :selected-task="selectedTask" :selected-patterns="selectedPatterns" :search-status-tone="searchStatusTone"
            :scanned-label="scannedLabel" :files-total-label="filesTotalLabel" :matched-file-count-label="matchedFileCountLabel" :total-matches-label="totalMatchesLabel"
            :bytes-label="bytesLabel" :running="selectedRunning" :loading-hits="loadingHits" :hits-total="hitsTotal" :volume-label="volumes.labelOf" />
        </template>

        <WorkspaceStartState v-else :icon="Search" :loading="loadingTasks"
          :title="historyError ? tr('读取搜索记录失败') : loadingTasks ? tr('正在读取搜索记录…') : tr('还没有搜索记录')"
          :description="historyError || undefined"
          :action-label="historyError ? tr('重试') : undefined" :action-icon="historyError ? RefreshCw : undefined" @action="history.refreshTasks()">
          <template #toolbar><button class="ui-btn ghost" :aria-pressed="historyVisible" @click="historyVisible = !historyVisible"><PanelLeft :size="14" />{{ tr("搜索记录") }}</button></template>
          <!-- Before the first search, the presets: a click adds one to the query. -->
          <template v-if="!historyError && !loadingTasks" #actions>
            <div class="preset-start">
              <section v-for="group in presets.groups.value" :key="`${group.builtin}:${group.name}`" class="preset-start-group">
                <h3 class="preset-start-title">{{ group.builtin ? tr(group.name) : group.name }}</h3>
                <div class="preset-start-items">
                  <button v-for="preset in group.presets" :key="preset.id" type="button" class="ui-btn sm" :title="presetText(preset)" @click="startWithPreset(preset)">
                    <component :is="PATTERN_KIND_ICONS[preset.patterns[0]?.kind ?? 'text']" :size="13" aria-hidden="true" />{{ preset.builtin ? tr(preset.name) : preset.name }}
                  </button>
                </div>
              </section>
            </div>
          </template>
        </WorkspaceStartState>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import { tr } from '../../../composables/useLocale';

import { computed, nextTick, ref, watch } from 'vue';
import { CircleAlert, RefreshCw, PanelLeft, Search } from 'lucide-vue-next';
import UiTransition from '../../../components/ui/UiTransition.vue';
import WorkspaceStartState from '../../../components/layout/WorkspaceStartState.vue';
import SearchQueryBar from './SearchQueryBar.vue';
import SearchFacetBar from './SearchFacetBar.vue';
import SearchHistoryList from './SearchHistoryList.vue';
import SearchHitTable from './SearchHitTable.vue';
import SearchTaskFeedback from './SearchTaskFeedback.vue';
import SearchResultsFooter from './SearchResultsFooter.vue';
import SearchHitDetail from './SearchHitDetail.vue';
import { useSearchQuery } from '../composables/useSearchQuery';
import { useSearchHistory } from '../composables/useSearchHistory';
import { useSearchHits } from '../composables/useSearchHits';
import { useSearchExecution } from '../composables/useSearchExecution';
import { useSearchExport } from '../composables/useSearchExport';
import { useSearchFacets } from '../composables/useSearchFacets';
import { useSearchHashes } from '../composables/useSearchHashes';
import { useSearchVolumes } from '../composables/useSearchVolumes';
import { useSearchPresets } from '../composables/useSearchPresets';
import { useSearchRequests } from '../composables/useSearchRequests';
import { presetText } from '../model/searchPresets';
import { PATTERN_KIND_ICONS } from './patternIcons';
import { copyPending, copyText } from '../../../composables/clipboard';
import { caseLink } from '../../../lib/ipc/cases';
import { searchOptionsOf, queryOfRecord, scopeOfNodes } from '../model/searchQuery';
import type { GlobalSearchHistoryEntry, GlobalSearchHit, SearchPreset } from '../../../lib/ipc/search';
import type { FileLocationTarget } from '../../../lib/models/fileLocation';
import type { ImageId } from '../../../lib/ipc/ids';
const props = defineProps<{ imageId: ImageId; locating?: boolean }>();
const emit = defineEmits<{ close: []; 'open-file': [target: FileLocationTarget] }>();
const history = useSearchHistory({ imageId: () => props.imageId });
const { historyVisible, tasks, loadingTasks, historyError, selectedSearchId, deletingTaskId, runningProgress,
  selectedTask, selectedRunning, progressPercent, filesTotalLabel, totalMatchesLabel,
  scannedLabel, selectedPatterns, matchedFileCountLabel, bytesLabel, searchStatusTone, cancelling,
  selectTask, deleteTask, cancelSelectedTask } = history;
const query = useSearchHits({ imageId: () => props.imageId, searchId: () => selectedSearchId.value, running: () => selectedRunning.value });
const { hits, hitsTotal, loadingHits, hitsError, retryHits, selectedHitSeq, selectedHit, filterKeywordDraft, filterKeyword,
  view, mergeSame, patternFilter, fileFilter, sourceKindFilter, encodingFilter, volumeFilter, sort, narrowed,
  clearResultFilter, applyFilters, ensureHitsThrough } = query;
const facets = useSearchFacets({ imageId: () => props.imageId, searchId: () => selectedSearchId.value, running: () => selectedRunning.value });
const hitTable = ref<InstanceType<typeof SearchHitTable> | null>(null);
const queryBar = ref<InstanceType<typeof SearchQueryBar> | null>(null);
const facetBar = ref<InstanceType<typeof SearchFacetBar> | null>(null);
// Joining files of the same content first fills in the MD5 of the hit files that have none (the
// file list keeps them too), then reloads the page grouped by it.
const hashes = useSearchHashes({
  finished: (searchId, summary) => {
    if (searchId !== selectedSearchId.value || !mergeSame.value) return;
    if (summary && summary.reused + summary.hashed > 0) void query.loadHitsFirstPage(true);
  },
});
const hashRun = computed(() => (selectedSearchId.value ? hashes.runs.get(selectedSearchId.value) : undefined) ?? null);
const hashOutcome = computed(() => (selectedSearchId.value ? hashes.outcomes.get(selectedSearchId.value) : undefined) ?? null);
function changeMerge(merge: boolean) {
  query.setMergeSame(merge);
  const searchId = selectedSearchId.value;
  if (merge && searchId && !selectedRunning.value) hashes.hash(props.imageId, searchId);
}
function cancelHash() {
  const searchId = selectedSearchId.value;
  if (searchId) void hashes.cancel(searchId);
}
const { startSearch } = useSearchExecution({
  imageId: () => props.imageId, selectedSearchId: () => selectedSearchId.value,
  refreshTasks: history.refreshTasks, acceptProgress: history.acceptProgress,
  // Progress of the selected search also counts its hits again, once a second at most.
  pollIncremental: () => { facets.refreshSoon(); return query.pollIncremental(); },
  loadFirstPage: query.loadHitsFirstPage,
});
const search = useSearchQuery({
  imageId: () => props.imageId,
  selectedTask: () => selectedTask.value,
  running: () => selectedRunning.value,
  onSearch: startSearch,
  onStop: () => void cancelSelectedTask(),
});
const volumes = useSearchVolumes({ imageId: () => props.imageId });
const presets = useSearchPresets();
// The start page lists the presets; the query bar's list reads the same.
watch(() => !selectedTask.value && !loadingTasks.value && !historyError.value, empty => { if (empty) void presets.load(); }, { immediate: true });
/** From the start page: a preset's patterns join the query. */
function startWithPreset(preset: SearchPreset) {
  for (const pattern of preset.patterns) search.addPattern(pattern);
  queryBar.value?.focusInput();
}
// Other pages ask for a scope (the file list's "search here") or for the input (Ctrl+Shift+F):
// the draft takes the nodes as its scope and the input is focused, nothing searched yet.
const requests = useSearchRequests();
function focusQueryInput() {
  void nextTick(() => queryBar.value?.focusInput(true));
}
watch([() => requests.pendingScope.value, () => props.imageId], () => {
  const request = requests.takeScope(props.imageId);
  if (!request) return;
  search.limitTo(scopeOfNodes(request.items));
  focusQueryInput();
}, { immediate: true });
watch(() => requests.pendingFocus.value, pending => {
  if (pending && requests.takeFocus()) focusQueryInput();
}, { immediate: true });
// Condition chips name partitions: the list is read with the page.
watch(() => props.imageId, () => void volumes.ensure(), { immediate: true });
const { exporting, exportResults, exportTask } = useSearchExport({
  imageId: () => props.imageId, selectedTask: () => selectedTask.value,
  keyword: () => filterKeyword.value, distinct: () => query.distinctMode.value,
  filter: () => query.hitFilter.value, sort: () => sort.value,
});

/** A record's search, run again as it ran. */
function rerunTask(task: GlobalSearchHistoryEntry) {
  search.loadRecord(task);
  startSearch(searchOptionsOf(queryOfRecord(task)));
}
function loadTask(task: GlobalSearchHistoryEntry) {
  search.loadRecord(task);
  queryBar.value?.focusInput();
}
function copyQuery(text: string) {
  void copyText(text, tr('查询'));
}
function clearAllFilters() {
  filterKeywordDraft.value = '';
  filterKeyword.value = '';
  patternFilter.value = [];
  fileFilter.value = null;
  sourceKindFilter.value = [];
  encodingFilter.value = [];
  volumeFilter.value = [];
  void query.loadHitsFirstPage();
}
function onlyPattern(hit: GlobalSearchHit) {
  query.showPatterns([{ pattern: hit.pattern, pattern_kind: hit.pattern_kind }]);
}
/** The matched text of a hit joins the query as a text pattern, to follow the same value. */
function searchText(text: string) {
  search.addPattern({ kind: 'text', text });
  queryBar.value?.focusInput();
}
/** Ctrl+F filters the results. */
function onPageKeydown(event: KeyboardEvent) {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== 'f' || !selectedTask.value) return;
  event.preventDefault();
  facetBar.value?.focusKeyword();
}
/** A hit's file, with the matched bytes to highlight. */
function hitLocation(hit: GlobalSearchHit): FileLocationTarget {
  return { imageId: props.imageId, nodeId: hit.node_id, offset: hit.file_offset, length: hit.match_len };
}
function openHit(hit: GlobalSearchHit) {
  if (props.locating) return;
  emit('open-file', hitLocation(hit));
}
function copyHitLink(hit: GlobalSearchHit) {
  void copyPending(caseLink(hitLocation(hit)), tr("链接"));
}
defineExpose({ focusQuery: () => queryBar.value?.focusInput(true) });
</script>
<style scoped src="../../../styles/analysis-workspace.css"></style>
<style scoped>
.search-page {
  flex-direction: column;
  container: search-page / inline-size;
}

.search-body {
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
}

/* The presets take the width of the page, not of their widest group. */
.search-page :deep(.ui-empty-actions:has(> .preset-start)) {
  align-self: stretch;
}

.preset-start {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 16px 24px;
  width: min(880px, 100%);
  margin-top: 8px;
  text-align: left;
}

.preset-start-group {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.preset-start-title {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 600;
}

.preset-start-items {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
</style>
