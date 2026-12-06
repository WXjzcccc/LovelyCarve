<template>
  <UiPopover v-model:open="open" :anchor="anchor" :label="tr('搜索预设')" :width="360" initial-focus=".preset-filter input">
    <label class="ui-search preset-filter">
      <ListFilter :size="13" />
      <input v-model="filter" type="text" spellcheck="false" :placeholder="tr('筛选')" :aria-label="tr('筛选预设')" />
    </label>
    <div v-if="loading && !groups.length" class="preset-state"><Loader2 :size="13" class="spin" /><span>{{ tr('正在读取预设…') }}</span></div>
    <p v-else-if="failed" class="ui-field-error preset-state" role="alert">{{ tr('读取预设失败：{0}', { 0: failed }) }}</p>
    <div v-else class="preset-groups">
      <section v-for="group in shown" :key="`${group.builtin}:${group.name}`" class="preset-group">
        <h3 class="ui-menu-label">{{ group.builtin ? tr(group.name) : group.name }}</h3>
        <label
          v-for="preset in group.presets"
          :key="preset.id"
          class="ui-check preset-row"
          :title="presetText(preset)"
          @contextmenu="openMenu($event, preset)"
        >
          <input type="checkbox" :checked="presetChecked(preset, patterns)" @change="emit('toggle', preset, ($event.target as HTMLInputElement).checked)" @keydown="onRowKeydown($event, preset)" />
          <component :is="PATTERN_KIND_ICONS[preset.patterns[0]?.kind ?? 'text']" :size="13" class="preset-icon" aria-hidden="true" />
          <span class="preset-name">{{ preset.builtin ? tr(preset.name) : preset.name }}</span>
          <span v-if="preset.patterns.length > 1" class="ui-count">{{ preset.patterns.length }}</span>
        </label>
      </section>
      <p v-if="!shown.length" class="preset-state">{{ tr('没有匹配的预设') }}</p>
    </div>
    <footer class="preset-footer">
      <button type="button" class="ui-btn sm" :disabled="!patterns.length" @click="emit('save-current')"><BookmarkPlus :size="13" />{{ tr('存为预设') }}</button>
      <button type="button" class="ui-btn sm" @click="emit('import-list')"><FileText :size="13" />{{ tr('导入词表') }}</button>
      <button type="button" class="ui-btn sm ghost" @click="emit('manage')"><Settings2 :size="13" />{{ tr('管理预设') }}</button>
    </footer>
    <UiContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :entries="menuEntries" :label="tr('预设操作')" :heading="menu.target ? (menu.target.builtin ? tr(menu.target.name) : menu.target.name) : undefined" />
  </UiPopover>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import { BookmarkPlus, Copy, FileText, ListFilter, Loader2, Pencil, Settings2, Trash2 } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import UiPopover from '../../../components/ui/UiPopover.vue';
import UiContextMenu, { type UiContextMenuEntry } from '../../../components/ui/UiContextMenu.vue';
import { isContextMenuKey, useContextMenu } from '../../../composables/useContextMenu';
import type { SearchPattern, SearchPreset } from '../../../lib/ipc/search';
import { filterPresetGroups, presetChecked, presetText, type PresetGroup } from '../model/searchPresets';
import { PATTERN_KIND_ICONS } from './patternIcons';

const props = defineProps<{
  anchor: HTMLElement | null;
  groups: PresetGroup[];
  /** The query's patterns: a preset is checked while all of its are there. */
  patterns: SearchPattern[];
  loading: boolean;
  failed: string;
}>();
const open = defineModel<boolean>('open', { required: true });
const emit = defineEmits<{
  toggle: [preset: SearchPreset, checked: boolean];
  'save-current': [];
  'import-list': [];
  manage: [];
  copy: [preset: SearchPreset];
  edit: [preset: SearchPreset];
  delete: [preset: SearchPreset];
}>();

const filter = ref('');
const shown = computed(() => filterPresetGroups(props.groups, filter.value));

const { menu, openFromEvent, openBelow } = useContextMenu<SearchPreset>();
function openMenu(event: MouseEvent, preset: SearchPreset) {
  openFromEvent(event, preset);
}
function onRowKeydown(event: KeyboardEvent, preset: SearchPreset) {
  if (!isContextMenuKey(event)) return;
  event.preventDefault();
  openBelow(event.currentTarget as Element, preset);
}
const menuEntries = computed<UiContextMenuEntry[]>(() => {
  const preset = menu.target;
  if (!preset) return [];
  if (preset.builtin) return [{ id: 'copy', label: tr('复制为我的预设'), icon: Copy, action: () => emit('copy', preset) }];
  return [
    { id: 'edit', label: tr('编辑预设'), icon: Pencil, action: () => emit('edit', preset) },
    { id: 'copy', label: tr('复制为我的预设'), icon: Copy, action: () => emit('copy', preset) },
    { kind: 'separator' },
    { id: 'delete', label: tr('删除预设'), icon: Trash2, danger: true, action: () => emit('delete', preset) },
  ];
});
</script>

<style scoped>
.preset-filter {
  margin-bottom: 8px;
}

.preset-groups {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 360px;
  overflow-y: auto;
}

.preset-group {
  display: flex;
  flex-direction: column;
}

.preset-row {
  display: flex;
  min-height: 28px;
  padding: 0 8px;
  border-radius: var(--radius-md);
}

.preset-row:hover {
  background: var(--hover-bg);
}

.preset-icon {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.preset-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preset-state {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  padding: 12px 8px;
  color: var(--text-secondary);
  font-size: 12px;
}

.preset-footer {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--border-color);
}
</style>
