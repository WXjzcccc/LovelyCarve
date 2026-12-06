<template>
  <div class="query-bar" :class="{ running }" @keydown="onBarKeydown">
    <div class="query-row">
      <div class="ui-seg query-kinds" role="radiogroup" :aria-label="tr('模式类型')">
        <button
          v-for="kind in PATTERN_KINDS"
          :key="kind"
          type="button"
          class="ui-seg-item"
          role="radio"
          :aria-checked="search.inputKind.value === kind"
          :title="kindShortcut(kind)"
          @click="search.inputKind.value = kind; focusInput()"
        >
          <component :is="PATTERN_KIND_ICONS[kind]" :size="13" aria-hidden="true" />
          <span>{{ patternKindLabel(kind, tr) }}</span>
        </button>
      </div>
      <label class="ui-search query-input" :class="{ editing: search.editing.value !== null }">
        <component :is="PATTERN_KIND_ICONS[search.inputKind.value]" :size="14" aria-hidden="true" />
        <input
          ref="inputRef"
          v-model="search.input.value"
          type="text"
          spellcheck="false"
          autocomplete="off"
          :class="{ mono: search.inputKind.value !== 'text' }"
          :placeholder="placeholder"
          :aria-label="tr('搜索模式')"
          :aria-invalid="inputInvalid ? 'true' : undefined"
          :aria-describedby="inputInvalid ? errorId : undefined"
          @keydown="onInputKeydown"
          @paste="onPaste"
          @blur="search.normalizeInput()"
        />
        <button v-if="search.suggestsHex.value" type="button" class="ui-btn sm ghost query-suggestion" @click="search.inputKind.value = 'hex'; focusInput()">
          <Binary :size="13" />{{ tr('按十六进制搜索') }}
        </button>
        <button
          type="button"
          class="ui-icon-btn sm"
          :aria-pressed="probe.open.value"
          :title="tr('试匹配')"
          :aria-label="tr('试匹配')"
          @click="toggleProbe"
        ><FlaskConical :size="15" /></button>
        <button
          type="button"
          class="ui-icon-btn sm"
          :aria-pressed="search.query.options.matchCase"
          :title="`${tr('区分大小写')} (${shortcutLabel('C')})`"
          :aria-label="tr('区分大小写')"
          @click="search.query.options.matchCase = !search.query.options.matchCase"
        ><CaseSensitive :size="16" /></button>
      </label>
      <button
        ref="presetButton"
        type="button"
        class="ui-btn"
        :aria-expanded="presetsOpen"
        aria-haspopup="dialog"
        @click="togglePresets"
      ><BookMarked :size="14" />{{ tr('预设') }}</button>
      <button
        ref="scopeButton"
        type="button"
        class="ui-btn"
        :aria-expanded="scopeOpen"
        aria-haspopup="dialog"
        @click="toggleScope"
      ><SlidersHorizontal :size="14" />{{ tr('范围与选项') }}</button>
      <button
        type="button"
        class="ui-btn query-submit"
        :class="action === 'stop' ? 'danger' : 'primary'"
        :disabled="submitDisabled"
        :title="submitDisabled ? search.blockedReason.value ?? undefined : undefined"
        @click="void search.submit()"
      >
        <Loader2 v-if="stopping" :size="14" class="spin" />
        <component :is="actionIcon" v-else :size="14" />
        <span>{{ actionLabel }}</span>
      </button>
    </div>
    <SearchPatternChips
      v-if="search.query.patterns.length || conditions.length"
      :patterns="search.query.patterns"
      :checks="search.chipChecks.value"
      :conditions="conditions"
      :flashed="search.flashed.value"
      :error-id="errorId"
      :error-index="search.patternError.value?.at === 'chip' ? search.patternError.value.index : undefined"
      @edit="editChip"
      @remove="search.removeChip"
      @open-condition="openCondition"
      @reset-condition="id => resetCondition(search.query, id)"
      @clear="clearAll"
      @save-pattern="index => savePatterns([search.query.patterns[index]])"
    />
    <p v-if="errorText" :id="errorId" class="ui-field-error query-error" role="alert"><CircleAlert :size="12" />{{ errorText }}</p>
    <SearchProbeStrip v-if="probe.open.value" ref="probeStrip" :probe="probe" @close="toggleProbe" />
    <div v-if="running" class="query-progress ui-progress" :class="{ indeterminate: progressPercent === null }" role="progressbar" :aria-label="tr('搜索进度')" :aria-valuenow="progressPercent ?? undefined" aria-valuemin="0" aria-valuemax="100">
      <span :style="progressPercent === null ? undefined : { width: `${progressPercent}%` }"></span>
    </div>
    <SearchPresetPopover
      v-model:open="presetsOpen"
      :anchor="presetButton"
      :groups="presets.groups.value"
      :patterns="search.searchPatterns.value"
      :loading="presets.loading.value"
      :failed="presets.failed.value"
      @toggle="togglePreset"
      @save-current="savePatterns(search.searchPatterns.value)"
      @import-list="importWordList"
      @manage="manage(null)"
      @copy="copyPreset"
      @edit="manage"
      @delete="preset => void presets.remove(preset)"
    />
    <SearchPresetDialog
      ref="presetDialog"
      v-model:open="dialogOpen"
      :user-presets="presets.userPresets.value"
      :initial="dialogInitial"
      :saving="savingPreset"
      @save="savePreset"
      @delete="preset => void presets.remove(preset)"
      @import="void presets.importFile()"
      @export="ids => void presets.exportPresets(ids)"
    />
    <SearchScopePopover
      ref="scopePanel"
      v-model:open="scopeOpen"
      :anchor="scopeButton"
      :image-id="imageId"
      :query="search.query"
      :volumes="volumes"
      :volumes-loading="volumesLoading"
      :field-errors="search.fieldErrors.value"
    />
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, useId } from 'vue';
import { Binary, BookMarked, CaseSensitive, CircleAlert, FlaskConical, Loader2, RotateCcw, Search, SlidersHorizontal, Square } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import type { ImageId } from '../../../lib/ipc/ids';
import type { SearchPattern, SearchPatternKind, SearchPreset } from '../../../lib/ipc/search';
import { PATTERN_KINDS, conditionChips, patternKindLabel, resetCondition, type ConditionChip, defaultScope } from '../model/searchQuery';
import type { useSearchQuery } from '../composables/useSearchQuery';
import type { useSearchPresets } from '../composables/useSearchPresets';
import { useSearchProbe } from '../composables/useSearchProbe';
import type { SearchVolume } from '../composables/useSearchVolumes';
import { draftPreset, withoutPreset } from '../model/searchPresets';
import SearchPatternChips from './SearchPatternChips.vue';
import SearchPresetDialog from './SearchPresetDialog.vue';
import SearchPresetPopover from './SearchPresetPopover.vue';
import SearchProbeStrip from './SearchProbeStrip.vue';
import SearchScopePopover from './SearchScopePopover.vue';
import { PATTERN_KIND_ICONS } from './patternIcons';

const props = defineProps<{
  imageId: ImageId;
  search: ReturnType<typeof useSearchQuery>;
  presets: ReturnType<typeof useSearchPresets>;
  running: boolean;
  stopping: boolean;
  progressPercent: number | null;
  volumes: SearchVolume[];
  volumesLoading: boolean;
  volumeLabel: (key: string) => string;
}>();
const emit = defineEmits<{ 'focus-results': []; 'open-scope': [] }>();

const inputRef = ref<HTMLInputElement | null>(null);
const scopeButton = ref<HTMLElement | null>(null);
const scopePanel = ref<InstanceType<typeof SearchScopePopover> | null>(null);
const scopeOpen = ref(false);
const errorId = useId();

// ── Sample probe ──
const probe = useSearchProbe({ query: props.search.query, patterns: () => props.search.searchPatterns.value });
const probeStrip = ref<InstanceType<typeof SearchProbeStrip> | null>(null);

/** Opens the sample strip with its text area focused, or closes it back to the input. */
async function toggleProbe() {
  probe.open.value = !probe.open.value;
  await nextTick();
  if (probe.open.value) probeStrip.value?.focus();
  else focusInput();
}

// ── Presets ──
const presetButton = ref<HTMLElement | null>(null);
const presetDialog = ref<InstanceType<typeof SearchPresetDialog> | null>(null);
const presetsOpen = ref(false);
const dialogOpen = ref(false);
const dialogInitial = ref<SearchPreset | null>(null);
const savingPreset = ref(false);

function togglePresets() {
  presetsOpen.value = !presetsOpen.value;
  if (presetsOpen.value) void props.presets.load();
}

/** Checking a preset adds its patterns; unchecking takes them off. */
function togglePreset(preset: SearchPreset, checked: boolean) {
  if (checked) for (const pattern of preset.patterns) props.search.addPattern(pattern);
  else props.search.replacePatterns(withoutPreset(props.search.query.patterns, preset));
}

/** Opens the preset manager on a preset, a draft, or (`null`) the first preset. */
function manage(preset: SearchPreset | null) {
  presetsOpen.value = false;
  dialogInitial.value = preset;
  dialogOpen.value = true;
  void props.presets.load();
}

function savePatterns(patterns: SearchPattern[]) {
  if (patterns.length) manage(draftPreset(patterns, patterns.length === 1 ? patterns[0].label ?? '' : ''));
}

function copyPreset(preset: SearchPreset) {
  manage(draftPreset(preset.patterns, tr('{0} 副本', { 0: preset.builtin ? tr(preset.name) : preset.name }), preset.builtin ? '' : preset.group));
}

async function savePreset(preset: SearchPreset) {
  savingPreset.value = true;
  try {
    const saved = await props.presets.save(preset);
    if (saved) presetDialog.value?.show(saved);
  } finally {
    savingPreset.value = false;
  }
}

/** The patterns of a word list join the query, in the kind the input is set to. */
async function importWordList() {
  presetsOpen.value = false;
  const patterns = await props.presets.readWordList(props.search.inputKind.value);
  for (const pattern of patterns) props.search.addPattern(pattern);
  if (patterns.length) focusInput();
}

/** macOS keeps ⌥ letters for typing; its shortcuts add ⌘. */
const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
const shortcutLabel = (key: string) => (isMac ? `⌥⌘${key}` : `Alt+${key}`);
const kindShortcut = (kind: SearchPatternKind) => (kind === 'regex' ? shortcutLabel('R') : kind === 'hex' ? shortcutLabel('H') : undefined);

const conditions = computed(() => conditionChips(props.search.query, tr, props.volumeLabel));
const action = computed(() => props.search.action.value);
const submitDisabled = computed(() => (action.value === 'stop' ? props.stopping : Boolean(props.search.blockedReason.value)));
const actionLabel = computed(() => (action.value === 'stop' ? tr('停止') : action.value === 'rerun' ? tr('重新搜索') : tr('搜索')));
const actionIcon = computed(() => (action.value === 'stop' ? Square : action.value === 'rerun' ? RotateCcw : Search));
const inputInvalid = computed(() => props.search.patternError.value?.at === 'input');
const errorText = computed(() => props.search.patternError.value?.text ?? props.search.fieldError.value ?? (props.search.checkFailed.value ? tr('校验模式失败：{0}', { 0: props.search.checkFailed.value }) : null));
const placeholder = computed(() => ({ text: tr('关键词'), regex: tr('正则表达式'), hex: tr('十六进制字节') })[props.search.inputKind.value]);

function focusInput(select = false) {
  inputRef.value?.focus();
  if (select) inputRef.value?.select();
}

function editChip(index: number) {
  props.search.editChip(index);
  focusInput();
}

function toggleScope() {
  scopeOpen.value = !scopeOpen.value;
  if (scopeOpen.value) emit('open-scope');
}

function openCondition(condition: ConditionChip) {
  emit('open-scope');
  scopeOpen.value = true;
  scopePanel.value?.focusSection(condition.section);
}

function clearAll() {
  props.search.clearChips();
  Object.assign(props.search.query.scope, defaultScope());
  for (const condition of conditions.value) resetCondition(props.search.query, condition.id);
  focusInput();
}

/** Alt+R, Alt+H and Alt+C (⌥⌘ on macOS) anywhere in the bar. */
function onBarKeydown(event: KeyboardEvent) {
  const chord = isMac ? event.altKey && event.metaKey && !event.ctrlKey : event.altKey && !event.ctrlKey && !event.metaKey;
  if (!chord || event.shiftKey || event.isComposing) return;
  // The key's place, since ⌥ changes the character on macOS; the character where it has none.
  const letter = event.code?.startsWith('Key') ? event.code.slice(3) : event.key.toUpperCase();
  if (letter === 'R') props.search.toggleKind('regex');
  else if (letter === 'H') props.search.toggleKind('hex');
  else if (letter === 'C') props.search.query.options.matchCase = !props.search.query.options.matchCase;
  else return;
  event.preventDefault();
  event.stopPropagation();
}

function onInputKeydown(event: KeyboardEvent) {
  // Enter that confirms an input method's composition does not search.
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === 'Enter') {
    event.preventDefault();
    if (event.shiftKey) props.search.commitInput();
    else void props.search.submit();
    return;
  }
  if (event.key === 'Backspace' && !event.altKey && !event.ctrlKey && !event.metaKey) {
    const element = event.currentTarget as HTMLInputElement;
    if (element.selectionStart === 0 && element.selectionEnd === 0 && props.search.editLastChip()) {
      event.preventDefault();
      // The taken chip's text is in the box: the caret goes after it.
      requestAnimationFrame(() => element.setSelectionRange(element.value.length, element.value.length));
    }
    return;
  }
  if (event.key === 'ArrowDown' && !event.altKey && !event.shiftKey) {
    event.preventDefault();
    emit('focus-results');
  }
}

function onPaste(event: ClipboardEvent) {
  const text = event.clipboardData?.getData('text/plain') ?? '';
  if (props.search.pasteLines(text)) event.preventDefault();
}

defineExpose({ focusInput });
</script>

<style scoped>
.query-bar {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex-shrink: 0;
  padding: 10px 12px;
  border-bottom: 1px solid var(--border-color);
  background: var(--surface-secondary);
}

.query-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.query-input {
  flex: 1;
  min-width: 200px;
  height: 32px;
  padding-right: 3px;
}

.query-input > input {
  font-size: 13px;
}

.query-input > input.mono {
  font-family: var(--font-mono);
  font-size: 12px;
}

.query-input.editing {
  border-style: dashed;
}

.query-suggestion {
  flex-shrink: 0;
}

.query-submit {
  min-width: 96px;
  justify-content: center;
}

.query-error {
  margin: 0;
}

/* The progress runs along the bar's bottom edge, over its border, so the bar keeps its height. */
.query-progress {
  position: absolute;
  right: 0;
  bottom: -1px;
  left: 0;
  height: 2px;
  border-radius: 0;
  background: transparent;
}

@container search-page (max-width: 760px) {
  .query-kinds > .ui-seg-item > span { display: none; }
}
</style>
