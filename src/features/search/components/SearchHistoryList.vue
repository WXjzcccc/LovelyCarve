<template>
  <aside class="task-pane">
    <header class="task-pane-header">
      <strong class="task-pane-title">{{ tr("搜索记录") }}</strong>
      <span class="history-count mono">{{ tasks.length }}</span>
      <button class="ui-icon-btn sm" :aria-label="tr('收起搜索记录')" :title="tr('收起搜索记录')" @click="emit('close')"><X :size="14" /></button>
    </header>
    <div class="task-scroll">
      <div v-if="loadingTasks && tasks.length === 0" class="task-state">
        <Loader2 :size="15" class="spin" />
        <span>{{ tr("正在读取任务…") }}</span>
      </div>
      <div v-else-if="tasks.length === 0 && !historyError" class="task-state empty">
        <SearchX :size="18" />
        <span>{{ tr("还没有搜索任务") }}</span>
      </div>
      <ul v-else class="task-list">
        <li
          v-for="task in tasks"
          :key="task.search_id"
          :class="{ active: selectedSearchId === task.search_id }"
          @contextmenu="openFromEvent($event, task)"
        >
          <button class="task-open" type="button" :title="taskFullTitle(task)" @click="emit('select', task)" @keydown="onItemKeydown($event, task)">
            <span class="task-status" :class="`status-${task.status}`">
              <Loader2 v-if="task.status === 'running'" :size="13" class="spin" />
              <CheckCircle2 v-else-if="task.status === 'success'" :size="13" />
              <CircleSlash v-else-if="task.status === 'cancelled'" :size="13" />
              <CircleAlert v-else :size="13" />
            </span>
            <span class="task-title">{{ querySummary(task.patterns, tr) }}</span>
            <span class="task-count mono">
              {{ (runningInfoOf(task)?.hits ?? task.total_matches).toLocaleString() }}
            </span>
            <span class="task-meta">
              <span class="mono">{{ formatTaskTime(task) }}</span>
              <span class="ui-badge sm" :class="statusTone(task.status)">{{ statusLabel(task.status, tr) }}</span>
              <span v-if="task.truncated || task.unindexed?.length" class="ui-badge sm warn">{{ tr("不完整") }}</span>
              <Pin v-if="task.pinned" :size="12" class="task-pinned" :aria-label="tr('已固定')" />
            </span>
            <span
              v-if="task.status === 'running'"
              class="task-progress"
              :class="{ indeterminate: progressPercentOf(task) === null }"
            >
              <span :style="progressPercentOf(task) === null ? undefined : { width: `${progressPercentOf(task)}%` }"></span>
            </span>
          </button>
          <button
            class="task-delete"
            :class="{ deleting: deletingTaskId === task.search_id }"
            type="button"
            :title="deleteTitle(task)"
            :aria-label="tr('删除搜索 {0}', { 0: querySummary(task.patterns, tr) })"
            :disabled="deletingTaskId !== null"
            @click.stop="emit('delete', task)"
          >
            <Loader2 v-if="deletingTaskId === task.search_id" :size="12" class="spin" />
            <Trash2 v-else :size="12" />
          </button>
        </li>
      </ul>
    </div>
    <UiContextMenu
      v-model:open="menu.open"
      :x="menu.x"
      :y="menu.y"
      :entries="menuEntries"
      :label="tr('搜索记录操作')"
      :heading="menu.target ? querySummary(menu.target.patterns, tr) : undefined"
      :subheading="menu.target ? formatTaskTime(menu.target) : undefined"
    />
  </aside>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { ArrowUpToLine, CheckCircle2, CircleAlert, CircleSlash, ClipboardCopy, Download, Loader2, Pin, PinOff, RotateCcw, SearchX, Trash2, X } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import UiContextMenu, { type UiContextMenuEntry } from '../../../components/ui/UiContextMenu.vue';
import { isContextMenuKey, useContextMenu } from '../../../composables/useContextMenu';
import type { GlobalSearchHistoryEntry, GlobalSearchProgress } from '../../../lib/ipc/search';
import { formatPatternLines, querySummary } from '../model/searchQuery';
import { formatTaskTime, searchProgressPercent, statusLabel } from '../model/searchTaskView';

const props = defineProps<{
  tasks: GlobalSearchHistoryEntry[]; loadingTasks: boolean; historyError: string; selectedSearchId: string | null;
  deletingTaskId: string | null; progress: ReadonlyMap<string, GlobalSearchProgress>;
}>();
const emit = defineEmits<{
  close: []; select: [task: GlobalSearchHistoryEntry]; delete: [task: GlobalSearchHistoryEntry];
  rerun: [task: GlobalSearchHistoryEntry]; load: [task: GlobalSearchHistoryEntry]; copy: [text: string];
  pin: [task: GlobalSearchHistoryEntry]; export: [task: GlobalSearchHistoryEntry];
}>();

const runningInfoOf = (task: GlobalSearchHistoryEntry) => props.progress.get(task.search_id) ?? null;
const progressPercentOf = (task: GlobalSearchHistoryEntry) => task.status === 'running' ? searchProgressPercent(runningInfoOf(task)) : null;
const statusTone = (status: string) => ({ running: 'info', success: 'success', failed: 'danger' } as Record<string, string>)[status] ?? '';
/** Every pattern on its own line. */
const taskFullTitle = (task: GlobalSearchHistoryEntry) => task.patterns.map(pattern => (pattern.label ? `${pattern.label}: ${pattern.text}` : pattern.text)).join('\n');

/** What the delete button of `task` does, or why it is disabled. */
function deleteTitle(task: GlobalSearchHistoryEntry) {
  if (props.deletingTaskId === null) return tr('删除整次搜索（含命中）');
  return props.deletingTaskId === task.search_id ? tr('正在删除…') : tr('请等待当前删除完成');
}

const { menu, openFromEvent, openBelow } = useContextMenu<GlobalSearchHistoryEntry>();
/** The ContextMenu key and Shift+F10 open the menu of the focused record below it. */
function onItemKeydown(event: KeyboardEvent, task: GlobalSearchHistoryEntry) {
  if (!isContextMenuKey(event)) return;
  event.preventDefault();
  openBelow(event.currentTarget as Element, task);
}
const menuEntries = computed<UiContextMenuEntry[]>(() => {
  const task = menu.target;
  if (!task) return [];
  const running = task.status === 'running';
  return [
    { id: 'rerun', label: tr('重新搜索'), icon: RotateCcw, disabled: running, action: () => emit('rerun', task) },
    { id: 'load', label: tr('载入到查询栏'), icon: ArrowUpToLine, action: () => emit('load', task) },
    { id: 'copy', label: tr('复制查询'), icon: ClipboardCopy, action: () => emit('copy', formatPatternLines(task.patterns)) },
    { id: 'pin', label: task.pinned ? tr('取消固定') : tr('固定'), icon: task.pinned ? PinOff : Pin, action: () => emit('pin', task) },
    { id: 'export', label: tr('导出'), icon: Download, disabled: running || task.record_count === 0, action: () => emit('export', task) },
    { kind: 'separator' },
    { id: 'delete', label: tr('删除搜索'), icon: Trash2, danger: true, disabled: props.deletingTaskId !== null, action: () => emit('delete', task) },
  ];
});
</script>

<style scoped src="../../../styles/analysis-workspace.css"></style>
<style scoped>
.task-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.task-pinned {
  flex-shrink: 0;
  color: var(--primary-color);
}
</style>
