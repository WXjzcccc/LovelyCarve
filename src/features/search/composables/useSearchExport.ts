
import { tr } from '../../../composables/useLocale';
import { onScopeDispose, ref, watch } from 'vue';
import { save } from '@tauri-apps/plugin-dialog';
import { globalSearchExport, type GlobalSearchDistinct, type GlobalSearchHistoryEntry, type GlobalSearchHitFilter, type GlobalSearchHitSort } from '../../../lib/ipc/search';
import { notifyError, notifyExportSuccess } from '../../../composables/useToast';
import { querySummary } from '../model/searchQuery';
import type { ImageId } from '../../../lib/ipc/ids';
interface SearchExportOptions {
  imageId: () => ImageId; selectedTask: () => GlobalSearchHistoryEntry | null;
  keyword: () => string; distinct: () => GlobalSearchDistinct;
  /** The table's filters and order; none when omitted. */
  filter?: () => GlobalSearchHitFilter; sort?: () => GlobalSearchHitSort;
}
interface ExportNarrowing { keyword?: string; distinct: GlobalSearchDistinct; filter?: GlobalSearchHitFilter; sort?: GlobalSearchHitSort }
export function useSearchExport(options: SearchExportOptions) {
  const exporting = ref(false);
  let generation = 0;
  let disposed = false;
  const current = (captured: number) => !disposed && captured === generation;
  /** Exports the hits of `task` as CSV, narrowed as given. */
  async function exportHits(task: GlobalSearchHistoryEntry, narrowing: ExportNarrowing) {
    if (exporting.value || disposed) return;
    const captured = ++generation;
    const imageId = options.imageId();
    // The chooser is part of the operation: repeated clicks cannot start two exports.
    exporting.value = true;
    try {
      const destination = await save({
        title: tr("导出全局搜索结果"),
        defaultPath: tr("全局搜索-{0}.csv", { 0: querySummary(task.patterns, tr).slice(0, 24) }),
        filters: [{ name: 'CSV', extensions: ['csv'] }]
      });
      if (!destination || !current(captured)) return;
      const result = await globalSearchExport({ imageId, searchId: task.search_id, destination, ...narrowing });
      // Once started, host output remains actionable even if the visible selection changes.
      if (!disposed) notifyExportSuccess(result.output_path, tr("已导出 {0} 条命中", { 0: result.record_count.toLocaleString() }));
    } catch (error) { if (!disposed) notifyError(tr("导出失败"), String(error)); }
    finally { if (current(captured)) exporting.value = false; }
  }
  /** The selected search's hits under the table's filters, deduplication and order. */
  async function exportResults() {
    const task = options.selectedTask();
    if (!task) return;
    const sort = options.sort?.();
    await exportHits(task, {
      keyword: options.keyword() || undefined,
      distinct: options.distinct(),
      ...(options.filter ? { filter: options.filter() } : {}),
      ...(sort?.key ? { sort } : {}),
    });
  }
  /** Every hit of a search, from its record. */
  async function exportTask(task: GlobalSearchHistoryEntry) {
    await exportHits(task, { distinct: 'none' });
  }
  watch([options.imageId, () => options.selectedTask()?.search_id], () => { generation++; exporting.value = false; }, { flush: 'sync' });
  onScopeDispose(() => { disposed = true; generation++; });
  return { exporting, exportResults, exportTask };
}
