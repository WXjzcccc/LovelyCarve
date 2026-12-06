<template>
  <Teleport to="body">
    <Transition name="ui-modal">
      <div v-if="open" class="ui-modal-overlay" @keydown.esc.stop="close">
        <div class="ui-modal preset-dialog" role="dialog" aria-modal="true" :aria-labelledby="titleId" tabindex="-1">
          <header class="ui-modal-header">
            <span class="ui-modal-icon"><BookMarked :size="18" /></span>
            <div class="ui-modal-heading">
              <h2 :id="titleId" class="ui-modal-title">{{ tr('管理预设') }}</h2>
            </div>
            <button type="button" class="ui-icon-btn" :title="tr('关闭')" :aria-label="tr('关闭')" @click="close"><X :size="16" /></button>
          </header>
          <div class="ui-modal-body preset-dialog-body">
            <aside class="preset-dialog-list">
              <button type="button" class="ui-btn sm" @click="startNew"><Plus :size="13" />{{ tr('新建预设') }}</button>
              <ul v-if="userPresets.length" class="preset-dialog-items">
                <li v-for="preset in userPresets" :key="preset.id">
                  <button type="button" class="preset-dialog-item" :aria-pressed="draft.id === preset.id" @click="select(preset)">
                    <span class="preset-dialog-item-name">{{ preset.name }}</span>
                    <span class="preset-dialog-item-group">{{ preset.group || tr('我的预设') }}</span>
                  </button>
                </li>
              </ul>
              <p v-else class="preset-dialog-empty">{{ tr('还没有自己的预设') }}</p>
            </aside>
            <form :id="formId" class="preset-dialog-form" @submit.prevent="submit">
              <label class="ui-field">
                <span class="ui-field-label">{{ tr('名称') }}</span>
                <input ref="nameInput" v-model="draft.name" class="ui-input" type="text" :aria-invalid="nameError ? 'true' : undefined" :aria-describedby="nameError ? nameErrorId : undefined" />
                <span v-if="nameError" :id="nameErrorId" class="ui-field-error" role="alert">{{ nameError }}</span>
              </label>
              <label class="ui-field">
                <span class="ui-field-label">{{ tr('分组') }}</span>
                <input v-model="draft.group" class="ui-input" type="text" :placeholder="tr('我的预设')" />
              </label>
              <label class="ui-field preset-dialog-patterns">
                <span class="ui-field-label">{{ tr('模式') }}</span>
                <textarea v-model="text" class="ui-textarea mono" rows="10" spellcheck="false" :aria-invalid="patternsError ? 'true' : undefined" :aria-describedby="patternsError ? patternsErrorId : undefined"></textarea>
                <span v-if="patternsError" :id="patternsErrorId" class="ui-field-error" role="alert">{{ patternsError }}</span>
              </label>
            </form>
          </div>
          <footer class="ui-modal-footer preset-dialog-footer">
            <button type="button" class="ui-btn" @click="emit('import')"><Upload :size="13" />{{ tr('导入') }}</button>
            <button type="button" class="ui-btn" :disabled="!userPresets.length" @click="emit('export', userPresets.map(preset => preset.id))"><Download :size="13" />{{ tr('导出') }}</button>
            <span class="preset-dialog-spacer"></span>
            <button v-if="current" type="button" class="ui-btn danger" @click="emit('delete', current)"><Trash2 :size="13" />{{ tr('删除预设') }}</button>
            <button type="submit" :form="formId" class="ui-btn primary" :disabled="saving">
              <Loader2 v-if="saving" :size="13" class="spin" /><Save v-else :size="13" />{{ tr('保存预设') }}
            </button>
          </footer>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, reactive, ref, useId, watch } from 'vue';
import { BookMarked, Download, Loader2, Plus, Save, Trash2, Upload, X } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import { useDialogFocus } from '../../../composables/useDialogFocus';
import type { SearchPreset } from '../../../lib/ipc/search';
import { draftPreset, presetPatternsOfText, presetText } from '../model/searchPresets';

const props = defineProps<{
  userPresets: SearchPreset[];
  /** What the dialog opens on: a draft (no id) to save, a preset to edit, or the first preset. */
  initial: SearchPreset | null;
  saving: boolean;
}>();
const open = defineModel<boolean>('open', { required: true });
const emit = defineEmits<{
  save: [preset: SearchPreset];
  delete: [preset: SearchPreset];
  import: [];
  export: [ids: string[]];
}>();

const titleId = useId();
const formId = useId();
const nameErrorId = useId();
const patternsErrorId = useId();
const nameInput = ref<HTMLInputElement | null>(null);
const draft = reactive<SearchPreset>(draftPreset([]));
const text = ref('');
const touched = ref(false);
useDialogFocus(() => open.value, nameInput);

/** The stored preset being edited, if any. */
const current = computed(() => (draft.id ? props.userPresets.find(preset => preset.id === draft.id) ?? null : null));
const nameError = computed(() => (touched.value && !draft.name.trim() ? tr('预设名称不能为空') : null));
const patternsError = computed(() => (touched.value && !presetPatternsOfText(text.value).length ? tr('预设至少需要一个模式') : null));

function load(preset: SearchPreset) {
  Object.assign(draft, { ...preset, patterns: preset.patterns.map(pattern => ({ ...pattern })) });
  text.value = presetText(preset);
  touched.value = false;
}

function startNew() {
  load(draftPreset([]));
  nameInput.value?.focus();
}

function select(preset: SearchPreset) {
  load(preset);
}

watch(open, value => {
  if (!value) return;
  const first = props.userPresets[0];
  load(props.initial ?? first ?? draftPreset([]));
});

// A saved preset comes back with its id; a deleted one is left.
watch(() => props.userPresets, presets => {
  if (!open.value || !draft.id) return;
  if (!presets.some(preset => preset.id === draft.id)) load(presets[0] ?? draftPreset([]));
});

function submit() {
  touched.value = true;
  if (nameError.value || patternsError.value) return;
  emit('save', { ...draft, name: draft.name.trim(), group: draft.group.trim(), patterns: presetPatternsOfText(text.value, draft.patterns) });
}

/** After a save: show the saved preset. */
function show(preset: SearchPreset) {
  load(preset);
}

function close() {
  open.value = false;
}

defineExpose({ show });
</script>

<style scoped>
.preset-dialog {
  width: min(720px, calc(100vw - 48px));
  max-height: calc(100vh - 64px);
}

.preset-dialog-body {
  display: grid;
  grid-template-columns: 200px minmax(0, 1fr);
  gap: 16px;
  min-height: 320px;
}

.preset-dialog-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}

.preset-dialog-items {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  list-style: none;
}

.preset-dialog-item {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  width: 100%;
  padding: 6px 10px;
  border: 0;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  text-align: left;
  cursor: pointer;
}

.preset-dialog-item:hover {
  background: var(--hover-bg);
}

.preset-dialog-item[aria-pressed='true'] {
  background: var(--sidebar-active-bg);
  color: var(--primary-color);
}

.preset-dialog-item:focus-visible {
  outline: 2px solid var(--primary-color);
  outline-offset: -2px;
}

.preset-dialog-item-name,
.preset-dialog-item-group {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preset-dialog-item-name {
  font-size: 12px;
  font-weight: 500;
}

.preset-dialog-item-group {
  color: var(--text-secondary);
  font-size: 11px;
}

.preset-dialog-empty {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12px;
}

.preset-dialog-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
}

.preset-dialog-patterns textarea {
  min-height: 180px;
}

.preset-dialog-footer {
  display: flex;
  align-items: center;
  gap: 8px;
}

.preset-dialog-spacer {
  flex: 1;
}
</style>
