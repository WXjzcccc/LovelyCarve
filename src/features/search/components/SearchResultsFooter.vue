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
              <span class="ui-footbar-stat">{{ tr("扫描") }} <strong>{{ running ? `${scannedLabel} / ${filesTotalLabel}` : scannedLabel }}</strong> {{ tr("个对象") }}</span>
              <span v-if="bytesLabel" class="ui-footbar-stat footer-bytes">{{ tr("读取") }} <strong>{{ bytesLabel }}</strong></span>
              <span class="ui-footbar-stat">{{ tr("search.foundIn") }} <strong :key="matchedFileCountLabel" class="ui-bump">{{ matchedFileCountLabel }}</strong> {{ tr("个文件") }}</span>
              <span class="ui-footbar-stat"><strong :key="totalMatchesLabel" class="ui-bump">{{ totalMatchesLabel }}</strong> {{ tr("处") }}</span>
              <span v-if="selectedTask.finished_ms" class="ui-footbar-stat footer-elapsed">{{ tr("耗时") }} <strong>{{ formatElapsedLabel(selectedTask) }}</strong></span>
              <button
                v-if="warnings.length"
                ref="warningButton"
                type="button"
                class="ui-badge sm warn footer-warning"
                :aria-expanded="warningsOpen"
                aria-haspopup="dialog"
                @click="warningsOpen = !warningsOpen"
              ><TriangleAlert :size="11" aria-hidden="true" />{{ tr("不完整") }}</button>
              <span class="ui-footbar-spacer"></span>
              <span v-if="loadingHits" class="footer-loading">
                <Loader2 :size="11" class="spin" /> {{ tr("加载中…") }}
              </span>
              <span class="footer-total mono">
                {{ hitsTotal.toLocaleString() }} {{ tr("条结果") }}
              </span>
              <UiPopover v-model:open="warningsOpen" :anchor="warningButton" :label="tr('结果不完整')" :width="340">
                <ul class="footer-warnings">
                  <li v-for="warning in warnings" :key="warning.id">
                    <strong>{{ warning.title }}</strong>
                    <span v-for="detail in warning.details" :key="detail" class="footer-warning-detail mono">{{ detail }}</span>
                  </li>
                </ul>
              </UiPopover>
            </footer>
</template>
<script setup lang="ts">
import { tr } from '../../../composables/useLocale';

import { computed, ref } from 'vue';
import { Loader2, TriangleAlert } from 'lucide-vue-next';
import UiPopover from '../../../components/ui/UiPopover.vue';
import { joinList } from '../../../i18n/translate';
import type { GlobalSearchHistoryEntry, SearchPattern } from '../../../lib/ipc/search';
import { patternDisplay } from '../model/searchQuery';
import { taskFullTitle, formatTaskTime, formatElapsedLabel, statusLabel } from '../model/searchTaskView';
import { PATTERN_KIND_ICONS } from './patternIcons';
const props = defineProps<{
  selectedTask: GlobalSearchHistoryEntry; selectedPatterns: { visible: SearchPattern[]; hidden: number };
  searchStatusTone: string; scannedLabel: string; filesTotalLabel: string; matchedFileCountLabel: string; totalMatchesLabel: string;
  /** Bytes read so far, or empty while none are known. */
  bytesLabel: string;
  running: boolean; loadingHits: boolean; hitsTotal: number;
  /** How the volumes of the unindexed list are named. */
  volumeLabel: (key: string) => string;
}>();
const warningButton = ref<HTMLElement | null>(null);
const warningsOpen = ref(false);
const footerTitle = computed(() => [
  taskFullTitle(props.selectedTask),
  formatTaskTime(props.selectedTask),
  joinList(props.selectedTask.codepages, tr),
].join('\n'));
/** Why the stored hits are not all there are. */
const warnings = computed(() => {
  const task = props.selectedTask;
  const list: { id: string; title: string; details: string[] }[] = [];
  if (task.truncated) list.push({ id: 'truncated', title: tr("总命中已达上限，结果不完整"), details: [tr('总上限 {0}', { 0: task.global_cap.toLocaleString() })] });
  if (task.read_errors > 0) list.push({ id: 'read', title: `${task.read_errors.toLocaleString()} ${tr("个对象读取失败已跳过")}`, details: [] });
  if (task.unindexed?.length) list.push({ id: 'unindexed', title: tr("{0} 个卷没有完整索引", { 0: task.unindexed.length }), details: task.unindexed.map(key => props.volumeLabel(key)) });
  return list;
});
</script>
<style scoped src="../../../styles/analysis-workspace.css"></style>
<style scoped>
.footer-warning {
  cursor: pointer;
}

.footer-warning:focus-visible {
  outline: 2px solid var(--primary-color);
  outline-offset: 1px;
}

.footer-warnings {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin: 0;
  padding: 0;
  list-style: none;
  font-size: 12px;
}

.footer-warnings li {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.footer-warnings strong {
  color: var(--sev-warn-fg);
  font-weight: 600;
}

.footer-warning-detail {
  color: var(--text-secondary);
  font-size: 11px;
}
</style>
