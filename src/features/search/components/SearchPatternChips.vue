<template>
  <div ref="rowRef" class="query-chips" role="list" :aria-label="tr('搜索条件')">
    <span
      v-for="(pattern, index) in patterns"
      :key="`p:${index}:${pattern.kind}:${pattern.text}`"
      data-chip
      role="listitem"
      class="query-chip"
      :class="[`kind-${pattern.kind}`, { invalid: invalidAt(index), flash: flashed === index, hidden: index >= visibleCount }]"
    >
      <button
        type="button"
        class="query-chip-main"
        :title="patternTitle(pattern, checks[index] ?? null)"
        :aria-invalid="invalidAt(index) || undefined"
        :aria-describedby="invalidAt(index) && errorIndex === index ? errorId : undefined"
        @click="emit('edit', index)"
        @contextmenu="chipMenu.openFromEvent($event, index)"
        @keydown="onChipKeydown($event, index)"
      >
        <component :is="PATTERN_KIND_ICONS[pattern.kind]" :size="12" aria-hidden="true" />
        <span class="query-chip-text" :class="{ mono: pattern.kind !== 'text' && !pattern.label }">{{ patternDisplay(pattern) }}</span>
      </button>
      <button type="button" class="query-chip-remove" :title="tr('移除')" :aria-label="tr('移除 {0}', { 0: patternDisplay(pattern) })" @click="emit('remove', index)"><X :size="11" /></button>
    </span>
    <span
      v-for="(condition, offset) in conditions"
      :key="`c:${condition.id}`"
      data-chip
      role="listitem"
      class="query-chip condition"
      :class="{ hidden: patterns.length + offset >= visibleCount }"
    >
      <button type="button" class="query-chip-main" :title="condition.title" @click="emit('open-condition', condition)">
        <span class="query-chip-text">{{ condition.label }}</span>
      </button>
      <button type="button" class="query-chip-remove" :title="tr('恢复默认')" :aria-label="tr('恢复默认：{0}', { 0: condition.label })" @click="emit('reset-condition', condition.id)"><X :size="11" /></button>
    </span>
    <button
      ref="moreRef"
      type="button"
      class="query-chip-more mono"
      :class="{ hidden: visibleCount >= total }"
      :aria-expanded="listOpen"
      :aria-label="tr('另外 {0} 项', { 0: total - visibleCount })"
      @click="listOpen = !listOpen"
    >+{{ total - visibleCount }}</button>
    <UiContextMenu
      v-model:open="chipMenu.menu.open"
      :x="chipMenu.menu.x"
      :y="chipMenu.menu.y"
      :entries="chipMenuEntries"
      :label="tr('模式操作')"
      :heading="chipMenu.menu.target !== null && patterns[chipMenu.menu.target] ? patternDisplay(patterns[chipMenu.menu.target]) : undefined"
    />
    <UiPopover v-model:open="listOpen" :anchor="moreRef" :label="tr('全部模式与条件')" :width="380" align="end">
    <label class="ui-search chip-list-filter">
      <ListFilter :size="13" />
      <input v-model="listFilter" type="text" spellcheck="false" :placeholder="tr('筛选')" :aria-label="tr('筛选模式与条件')" />
    </label>
    <ul class="chip-list">
      <li v-for="item in listed" :key="item.key" class="chip-list-row" :class="{ invalid: item.invalid }">
        <component :is="item.icon" v-if="item.icon" :size="13" class="chip-list-icon" aria-hidden="true" />
        <span class="chip-list-text" :class="{ mono: item.mono }" :title="item.title">{{ item.text }}</span>
        <span class="chip-list-kind">{{ item.kind }}</span>
        <button type="button" class="ui-icon-btn sm" :title="item.pattern ? tr('移除') : tr('恢复默认')" :aria-label="item.pattern ? tr('移除 {0}', { 0: item.text }) : tr('恢复默认：{0}', { 0: item.text })" @click="item.remove()"><X :size="12" /></button>
      </li>
      <li v-if="listed.length === 0" class="chip-list-empty">{{ tr('没有匹配的项') }}</li>
    </ul>
    <div class="chip-list-footer">
      <button type="button" class="ui-btn sm" @click="clearAll"><Eraser :size="13" />{{ tr('清空') }}</button>
    </div>
    </UiPopover>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch, type Component } from 'vue';
import { BookmarkPlus, Eraser, ListFilter, Pencil, Trash2, X } from 'lucide-vue-next';
import UiContextMenu, { type UiContextMenuEntry } from '../../../components/ui/UiContextMenu.vue';
import { isContextMenuKey, useContextMenu } from '../../../composables/useContextMenu';
import { tr } from '../../../composables/useLocale';
import { joinList } from '../../../i18n/translate';
import UiPopover from '../../../components/ui/UiPopover.vue';
import type { SearchPattern, SearchPatternCheck } from '../../../lib/ipc/search';
import { patternDisplay, patternIssueText, patternKindLabel, type ConditionChip, type ConditionId } from '../model/searchQuery';
import { useChipOverflow } from '../composables/useChipOverflow';
import { PATTERN_KIND_ICONS } from './patternIcons';

const props = defineProps<{
  patterns: SearchPattern[];
  /** The check of each pattern, in the same order; `null` until it is back. */
  checks: (SearchPatternCheck | null)[];
  conditions: ConditionChip[];
  flashed: number | null;
  /** The error line under the query bar and the chip it is about. */
  errorId?: string;
  errorIndex?: number;
}>();
const emit = defineEmits<{
  edit: [index: number];
  remove: [index: number];
  'open-condition': [condition: ConditionChip];
  'reset-condition': [id: ConditionId];
  clear: [];
  'save-pattern': [index: number];
}>();

// A pattern chip's menu: edit it, keep it as a preset, take it off.
const chipMenu = useContextMenu<number>();
function onChipKeydown(event: KeyboardEvent, index: number) {
  if (!isContextMenuKey(event)) return;
  event.preventDefault();
  chipMenu.openBelow(event.currentTarget as Element, index);
}
const chipMenuEntries = computed<UiContextMenuEntry[]>(() => {
  const index = chipMenu.menu.target;
  if (index === null || !props.patterns[index]) return [];
  return [
    { id: 'edit', label: tr('编辑'), icon: Pencil, action: () => emit('edit', index) },
    { id: 'save', label: tr('存为预设'), icon: BookmarkPlus, action: () => emit('save-pattern', index) },
    { kind: 'separator' },
    { id: 'remove', label: tr('移除'), icon: Trash2, danger: true, action: () => emit('remove', index) },
  ];
});

const rowRef = ref<HTMLElement | null>(null);
const moreRef = ref<HTMLElement | null>(null);
const total = computed(() => props.patterns.length + props.conditions.length);
/** The row keeps two lines of chips; the rest are behind "+N". */
const { visibleCount, measure } = useChipOverflow(rowRef, moreRef, 2);
const listOpen = ref(false);
const listFilter = ref('');

const invalidAt = (index: number) => props.checks[index]?.valid === false;

function patternTitle(pattern: SearchPattern, check: SearchPatternCheck | null): string {
  const lines = [pattern.label ? `${pattern.label}: ${pattern.text}` : pattern.text, patternKindLabel(pattern.kind, tr)];
  if (check?.issue) lines.push(patternIssueText(check.issue, tr));
  else if (check) lines.push(check.encodings.length ? tr('编码 {0}', { 0: joinList(check.encodings, tr) }) : tr('原始字节'));
  return lines.join('\n');
}

watch(
  () => [props.patterns.map(pattern => `${pattern.kind}:${pattern.label ?? ''}:${pattern.text}`).join('\n'), props.conditions.map(condition => condition.label).join('\n')],
  () => void nextTick(measure),
);
watch(total, count => { if (count === 0) listOpen.value = false; });

interface ListedItem {
  key: string;
  text: string;
  title?: string;
  kind: string;
  icon?: Component;
  mono: boolean;
  invalid: boolean;
  pattern: boolean;
  remove: () => void;
}

const listed = computed<ListedItem[]>(() => {
  const needle = listFilter.value.trim().toLowerCase();
  const items: ListedItem[] = [
    ...props.patterns.map((pattern, index) => ({
      key: `p:${index}`,
      text: patternDisplay(pattern),
      title: pattern.label ? pattern.text : undefined,
      kind: patternKindLabel(pattern.kind, tr),
      icon: PATTERN_KIND_ICONS[pattern.kind],
      mono: pattern.kind !== 'text' && !pattern.label,
      invalid: invalidAt(index),
      pattern: true,
      remove: () => emit('remove', index),
    })),
    ...props.conditions.map(condition => ({
      key: `c:${condition.id}`,
      text: condition.label,
      title: condition.title,
      kind: tr('条件'),
      mono: false,
      invalid: false,
      pattern: false,
      remove: () => emit('reset-condition', condition.id),
    })),
  ];
  return needle ? items.filter(item => `${item.text}\n${item.title ?? ''}`.toLowerCase().includes(needle)) : items;
});

function clearAll() {
  listOpen.value = false;
  emit('clear');
}

defineExpose({ measure });
</script>

<style scoped>
.query-chips {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.query-chip {
  --chip-tone: var(--primary-color);
  display: inline-flex;
  align-items: center;
  max-width: 280px;
  height: 24px;
  border: 1px solid color-mix(in srgb, var(--chip-tone) 32%, var(--border-color));
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--chip-tone) 9%, var(--surface-secondary));
  color: color-mix(in srgb, var(--chip-tone) 58%, var(--text-primary));
  font-size: 12px;
}

.query-chip.kind-regex { --chip-tone: var(--chart-4); }
.query-chip.kind-hex { --chip-tone: var(--chart-2); }

.query-chip.condition {
  border-color: var(--border-color);
  background: var(--surface-primary);
  color: var(--text-primary);
}

.query-chip.invalid {
  border-color: var(--sev-critical-border-strong);
  background: var(--sev-critical-bg);
  color: var(--sev-critical-fg);
}

.query-chip.hidden,
.query-chip-more.hidden {
  display: none;
}

:where(:root[data-motion='full']) .query-chip {
  animation: ui-pop-in var(--motion-normal) var(--ease-settle) backwards;
}

:where(:root[data-motion='full']) .query-chip.flash {
  animation: ui-bump var(--motion-slow) var(--ease-spring);
}

.query-chip-main {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  height: 100%;
  padding: 0 4px 0 8px;
  border: 0;
  border-radius: var(--radius-sm) 0 0 var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
}

.query-chip-main > svg {
  flex-shrink: 0;
}

.query-chip-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.query-chip-text.mono {
  font-family: var(--font-mono);
  font-size: 11px;
}

.query-chip-remove {
  display: inline-grid;
  place-items: center;
  flex-shrink: 0;
  width: 20px;
  height: 100%;
  border: 0;
  border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
  background: transparent;
  color: inherit;
  opacity: 0.7;
  cursor: pointer;
}

.query-chip-main:hover,
.query-chip-remove:hover {
  background: color-mix(in srgb, currentColor 10%, transparent);
  opacity: 1;
}

.query-chip-main:focus-visible,
.query-chip-remove:focus-visible,
.query-chip-more:focus-visible {
  outline: 2px solid var(--primary-color);
  outline-offset: -2px;
}

.query-chip-more {
  height: 24px;
  padding: 0 8px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--surface-primary);
  color: var(--text-secondary);
  font-size: 11px;
  cursor: pointer;
}

.query-chip-more:hover,
.query-chip-more[aria-expanded='true'] {
  color: var(--text-primary);
  background: var(--hover-bg);
}

.chip-list-filter {
  margin-bottom: 8px;
}

.chip-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
  max-height: 320px;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  list-style: none;
}

.chip-list-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 30px;
  padding: 0 4px 0 8px;
  border-radius: var(--radius-md);
  font-size: 12px;
}

.chip-list-row:hover {
  background: var(--hover-bg);
}

.chip-list-row.invalid {
  color: var(--sev-critical-fg);
}

.chip-list-icon {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.chip-list-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.chip-list-text.mono {
  font-family: var(--font-mono);
  font-size: 11px;
}

.chip-list-kind {
  flex-shrink: 0;
  color: var(--text-secondary);
  font-size: 11px;
}

.chip-list-empty {
  padding: 12px 8px;
  color: var(--text-secondary);
  font-size: 12px;
  text-align: center;
}

.chip-list-footer {
  display: flex;
  justify-content: flex-end;
  margin-top: 8px;
}
</style>
