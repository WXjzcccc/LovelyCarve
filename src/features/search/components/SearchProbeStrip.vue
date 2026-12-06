<template>
  <div class="probe-strip">
    <div class="probe-field">
      <!-- The matches are drawn behind the transparent text area, laid out exactly like its text. -->
      <div ref="backdropRef" class="probe-text probe-backdrop" aria-hidden="true"><template v-for="(segment, index) in segments" :key="index"><mark v-if="segment.matched">{{ segment.text }}</mark><template v-else>{{ segment.text }}</template></template>{{ ' ' }}</div>
      <textarea
        ref="textareaRef"
        v-model="probe.sample.value"
        class="ui-textarea probe-text probe-input"
        spellcheck="false"
        autocomplete="off"
        :placeholder="tr('样本文本')"
        :aria-label="tr('样本文本')"
        :aria-invalid="probe.tooLong.value ? 'true' : undefined"
        :aria-describedby="errorText ? errorId : undefined"
        @scroll="syncScroll"
        @keydown.esc.stop.prevent="emit('close')"
      ></textarea>
    </div>
    <div v-if="answer || probe.pending.value" class="probe-status" aria-live="polite">
      <Loader2 v-if="probe.pending.value" :size="12" class="spin" aria-hidden="true" />
      <span v-if="answer" class="probe-total">{{ totalText }}</span>
      <span v-for="row in rows" :key="row.index" class="ui-badge probe-pattern" :title="joinList(row.encodings, tr)">
        <component :is="PATTERN_KIND_ICONS[row.pattern.kind]" :size="12" aria-hidden="true" />
        <span class="probe-pattern-text" :class="{ mono: row.pattern.kind !== 'text' && !row.pattern.label }">{{ patternDisplay(row.pattern) }}</span>
        <span class="probe-pattern-count">{{ row.count }}</span>
      </span>
    </div>
    <p v-if="errorText" :id="errorId" class="ui-field-error probe-error" role="alert"><CircleAlert :size="12" />{{ errorText }}</p>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, useId, watch } from 'vue';
import { CircleAlert, Loader2 } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import { joinList } from '../../../i18n/translate';
import type { useSearchProbe } from '../composables/useSearchProbe';
import { probePatternCounts, probeSegments, type ProbeSegment } from '../model/searchProbe';
import { patternDisplay } from '../model/searchQuery';
import { PATTERN_KIND_ICONS } from './patternIcons';

const props = defineProps<{ probe: ReturnType<typeof useSearchProbe> }>();
const emit = defineEmits<{ close: [] }>();

const textareaRef = ref<HTMLTextAreaElement | null>(null);
const backdropRef = ref<HTMLElement | null>(null);
const errorId = useId();

const answer = computed(() => props.probe.answer.value);
/** Marks only while the answer is for the text shown; a newer text waits for its own. */
const segments = computed<ProbeSegment[]>(() => {
  const sample = props.probe.sample.value;
  const current = answer.value;
  return current && current.sample === sample ? probeSegments(sample, current.result.matches) : [{ text: sample, matched: false }];
});
const rows = computed(() => (answer.value ? probePatternCounts(answer.value.patterns, answer.value.result.matches) : []));
const totalText = computed(() => {
  const result = answer.value?.result;
  if (!result) return '';
  return result.truncated ? tr('{0}+ 处匹配', { 0: result.matches.length }) : tr('{0} 处匹配', { 0: result.matches.length });
});
const errorText = computed(() => {
  if (props.probe.tooLong.value) return tr('样本超过 64 KiB');
  return props.probe.failed.value ? tr('试匹配失败：{0}', { 0: props.probe.failed.value }) : null;
});

function syncScroll() {
  if (textareaRef.value && backdropRef.value) {
    backdropRef.value.scrollTop = textareaRef.value.scrollTop;
    backdropRef.value.scrollLeft = textareaRef.value.scrollLeft;
  }
}

// New marks keep the backdrop where the text area is scrolled.
watch(segments, () => requestAnimationFrame(syncScroll), { flush: 'post' });

function focus() {
  textareaRef.value?.focus();
}

defineExpose({ focus });
</script>

<style scoped>
.probe-strip {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}

.probe-field {
  position: relative;
  border-radius: var(--radius-md);
  background: var(--surface-secondary);
}

/* The backdrop and the text area share every property that moves text. */
.probe-text {
  box-sizing: border-box;
  margin: 0;
  padding: 8px 10px;
  font-family: var(--font-ui);
  font-size: 12px;
  font-weight: 400;
  line-height: 1.6;
  letter-spacing: normal;
  white-space: pre-wrap;
  overflow-wrap: break-word;
  word-break: normal;
  tab-size: 4;
  scrollbar-gutter: stable;
}

.probe-backdrop {
  position: absolute;
  inset: 0;
  overflow: hidden;
  border: 1px solid transparent;
  color: transparent;
  pointer-events: none;
}

.probe-backdrop mark {
  border-radius: 2px;
  background: var(--sev-warn-tag-bg);
  color: transparent;
}

.probe-input {
  position: relative;
  display: block;
  height: 76px;
  min-height: 52px;
  max-height: 240px;
  overflow-y: auto;
  background: transparent;
}

.probe-status {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  min-height: 20px;
  color: var(--text-secondary);
  font-size: 12px;
}

.probe-total {
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
}

.probe-pattern {
  max-width: 260px;
}

.probe-pattern-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.probe-pattern-text.mono {
  font-family: var(--font-mono);
}

.probe-pattern-count {
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
}

.probe-error {
  margin: 0;
}
</style>
