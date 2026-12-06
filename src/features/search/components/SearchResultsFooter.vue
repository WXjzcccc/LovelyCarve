<template>
            <footer class="ui-footbar result-footer">
              <span class="result-summary footer-task" :title="footerTitle">
                <span
                  v-for="pattern in selectedPatterns.visible"
                  :key="`${pattern.kind}:${pattern.text}`"
                  class="pattern-chip"
                  :class="[`kind-${pattern.kind}`, { mono: pattern.kind !== 'text' && !pattern.label }]"
                ><component :is="PATTERN_KIND_ICONS[pattern.kind]" :size="11" aria-hidden="true" />{{ patternDisplay(pattern) }}</span>
                <span v-if="selectedPatterns.hidden > 0" class="pattern-more">+{{ selectedPatterns.hidden }}</span>
              </span>
              <span class="ui-badge sm status-badge" :class="searchStatusTone">{{ statusLabel(selectedTask.status, tr) }}</span>
              <span class="ui-footbar-stat">{{ tr("扫描") }} <strong>{{ scannedLabel }}</strong> {{ tr("个对象") }}</span>
              <span class="ui-footbar-stat">{{ tr("search.foundIn") }} <strong :key="matchedFileCountLabel" class="ui-bump">{{ matchedFileCountLabel }}</strong> {{ tr("个文件 ·") }} <strong :key="totalMatchesLabel" class="ui-bump">{{ totalMatchesLabel }}</strong> {{ tr("处") }}</span>
              <span v-if="selectedTask.finished_ms" class="ui-footbar-stat footer-elapsed">{{ tr("耗时") }} <strong>{{ formatElapsedLabel(selectedTask) }}</strong></span>
              <span class="ui-footbar-spacer"></span>
              <span v-if="loadingHits" class="footer-loading">
                <Loader2 :size="11" class="spin" /> {{ tr("加载中…") }}
              </span>
              <span class="footer-total mono">
                {{ hitsTotal.toLocaleString() }} {{ tr("条结果") }}
              </span>
            </footer>
</template>
<script setup lang="ts">
import { tr } from '../../../composables/useLocale';

import { computed } from 'vue';
import { Loader2 } from 'lucide-vue-next';
import { joinList } from '../../../i18n/translate';
import type { GlobalSearchHistoryEntry, SearchPattern } from '../../../lib/ipc/search';
import { patternDisplay } from '../model/searchQuery';
import { taskFullTitle, formatTaskTime, formatElapsedLabel, statusLabel } from '../model/searchTaskView';
import { PATTERN_KIND_ICONS } from './patternIcons';
const props = defineProps<{
  selectedTask: GlobalSearchHistoryEntry; selectedPatterns: { visible: SearchPattern[]; hidden: number };
  searchStatusTone: string; scannedLabel: string; matchedFileCountLabel: string; totalMatchesLabel: string;
  loadingHits: boolean; hitsTotal: number;
}>();
const footerTitle = computed(() => [
  taskFullTitle(props.selectedTask),
  formatTaskTime(props.selectedTask),
  joinList(props.selectedTask.codepages, tr),
].join('\n'));
</script>
<style scoped src="../../../styles/analysis-workspace.css"></style>
