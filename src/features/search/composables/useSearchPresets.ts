import { computed, onScopeDispose, ref, shallowRef } from 'vue';
import { open as openFile, save as saveFile } from '@tauri-apps/plugin-dialog';
import { tr } from '../../../composables/useLocale';
import { confirm } from '../../../composables/useConfirm';
import { notifyError, notifyExportSuccess, notifyInfo } from '../../../composables/useToast';
import {
  searchPresetDelete,
  searchPresetExport,
  searchPresetImport,
  searchPresetList,
  searchPresetSave,
  searchWordListRead,
  type SearchPattern,
  type SearchPatternKind,
  type SearchPreset,
} from '../../../lib/ipc/search';
import { parsePatternLines } from '../model/searchQuery';
import { presetGroups } from '../model/searchPresets';

/**
 * The search presets: the built-in ones and the user's, read once and again after a change, and
 * the files presets and word lists come from.
 */
export function useSearchPresets() {
  const presets = shallowRef<SearchPreset[]>([]);
  const loading = ref(false);
  const failed = ref('');
  let loaded = false;
  let generation = 0;
  let disposed = false;

  const groups = computed(() => presetGroups(presets.value, tr));
  const userPresets = computed(() => presets.value.filter(preset => !preset.builtin));

  async function load(force = false) {
    if (disposed || (loaded && !force)) return;
    const captured = ++generation;
    loading.value = true;
    try {
      const listed = await searchPresetList();
      if (disposed || captured !== generation) return;
      presets.value = listed;
      failed.value = '';
      loaded = true;
    } catch (error) {
      if (!disposed && captured === generation) failed.value = String(error);
    } finally {
      if (!disposed && captured === generation) loading.value = false;
    }
  }

  /** Saves a user preset (a new one without an id); resolves to it, or `null` when it failed. */
  async function save(preset: SearchPreset): Promise<SearchPreset | null> {
    try {
      const saved = await searchPresetSave({ preset });
      await load(true);
      return saved;
    } catch (error) {
      if (!disposed) notifyError(tr('保存预设失败'), String(error));
      return null;
    }
  }

  async function remove(preset: SearchPreset): Promise<boolean> {
    const confirmed = await confirm({
      title: tr('删除预设'),
      message: tr('将删除预设「{0}」，已有的搜索记录不受影响。', { 0: preset.name }),
      confirmText: tr('删除预设'),
      danger: true,
    });
    if (!confirmed || disposed) return false;
    try {
      const deleted = await searchPresetDelete({ id: preset.id });
      await load(true);
      return deleted;
    } catch (error) {
      if (!disposed) notifyError(tr('删除预设失败'), String(error));
      return false;
    }
  }

  /** Adds the presets of a chosen JSON file; resolves to them. */
  async function importFile(): Promise<SearchPreset[]> {
    try {
      const source = await openFile({ title: tr('导入预设'), multiple: false, directory: false, filters: [{ name: 'JSON', extensions: ['json'] }] });
      if (typeof source !== 'string' || disposed) return [];
      const imported = await searchPresetImport({ source });
      await load(true);
      if (!disposed) notifyInfo(tr('已导入 {0} 个预设', { 0: imported.length }));
      return imported;
    } catch (error) {
      if (!disposed) notifyError(tr('导入预设失败'), String(error));
      return [];
    }
  }

  /** Writes the chosen presets to a new JSON file. */
  async function exportPresets(ids: string[]) {
    if (!ids.length) return;
    try {
      const destination = await saveFile({ title: tr('导出预设'), defaultPath: tr('搜索预设.json'), filters: [{ name: 'JSON', extensions: ['json'] }] });
      if (!destination || disposed) return;
      const count = await searchPresetExport({ destination, ids });
      if (!disposed) notifyExportSuccess(destination, tr('已导出 {0} 个预设', { 0: count }));
    } catch (error) {
      if (!disposed) notifyError(tr('导出预设失败'), String(error));
    }
  }

  /**
   * The patterns of a chosen word list, one a line; `re:`, `hex:` or `text:` before a line gives
   * its kind, other lines take `kind`.
   */
  async function readWordList(kind: SearchPatternKind): Promise<SearchPattern[]> {
    try {
      const path = await openFile({ title: tr('导入词表'), multiple: false, directory: false, filters: [{ name: tr('词表'), extensions: ['txt', 'lst', 'dic'] }] });
      if (typeof path !== 'string' || disposed) return [];
      const list = await searchWordListRead({ path });
      const patterns = parsePatternLines(list.text, kind);
      if (!disposed && !patterns.length) notifyInfo(tr('词表中没有模式'));
      return patterns;
    } catch (error) {
      if (!disposed) notifyError(tr('导入词表失败'), String(error));
      return [];
    }
  }

  onScopeDispose(() => {
    disposed = true;
    generation += 1;
  });

  return { presets, groups, userPresets, loading, failed, load, save, remove, importFile, exportPresets, readWordList };
}
