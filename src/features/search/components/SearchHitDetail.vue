<template>
  <DetailDock placement="bottom" :label="tr('文件详情')" :close-label="tr('关闭命中详情')" :title="hit.file_name" :content-key="hit.hit_seq" @close="$emit('close')">
    <FileDetailLayout :title="hit.file_name">
      <template #icon><FileNodeIcon :id="hit.node_id" :kind="hit.source_kind === 'file' ? 'file' : 'unallocated'" :name="hit.file_name" :size="20" /></template>
      <template #badges><span class="ui-badge">{{ tr("搜索命中") }}</span><span class="ui-badge">{{ sourceKindLabel(hit.source_kind, tr) }}</span></template>
      <FileDetailSection :title="hit.source_kind === 'file' ? tr('源文件') : tr('来源')">
        <button class="ui-btn link sm detail-source" type="button" :disabled="locating" :title="tr('定位文件并查看命中字节')" @click="$emit('open', hit)">
          <Loader2 v-if="locating" :size="14" class="spin" /><LocateFixed v-else :size="14" /><span>{{ hit.file_path || hit.file_name }}</span>
        </button>
        <FileDetailFields :fields="[{ label: tr('大小'), value: formatSearchFileSize(hit.file_size), mono: true }]" />
      </FileDetailSection>
      <FileDetailSection :title="tr('命中信息')">
        <FileDetailFields :fields="infoFields" />
      </FileDetailSection>
      <FileDetailSection v-if="hashFields.length" :title="tr('文件哈希')">
        <FileDetailFields :fields="hashFields" />
      </FileDetailSection>
      <FileDetailSection v-if="dump" :title="tr('命中字节')" wide>
        <div class="hex-dump mono" role="table" :aria-label="tr('十六进制转储')">
          <div v-for="row in dump" :key="row.offset" class="hex-row" role="row">
            <span class="hex-offset" role="rowheader">{{ formatDumpOffset(row.offset) }}</span>
            <span class="hex-bytes" role="cell"><span v-for="(cell, column) in row.cells" :key="column" class="hex-cell" :class="{ matched: cell?.matched, split: column === 8 }">{{ cell?.hex ?? '  ' }}</span></span>
            <span class="hex-ascii" role="cell"><span v-for="(cell, column) in row.cells" :key="column" :class="{ matched: cell?.matched }">{{ cell?.ascii ?? ' ' }}</span></span>
          </div>
        </div>
      </FileDetailSection>
      <FileDetailSection v-else :title="tr('命中上下文')" wide>
        <pre class="detail-block"><template v-for="(segment, index) in segments" :key="index"><mark v-if="segment.matched">{{ segment.text }}</mark><template v-else>{{ segment.text }}</template></template></pre>
      </FileDetailSection>
    </FileDetailLayout>
  </DetailDock>
</template>

<script setup lang="ts">
import { tr } from '../../../composables/useLocale';

import { computed } from 'vue';
import { Loader2, LocateFixed } from 'lucide-vue-next';
import DetailDock from '../../../components/layout/DetailDock.vue';
import FileNodeIcon from '../../../components/display/FileNodeIcon.vue';
import FileDetailLayout from '../../../components/layout/FileDetailLayout.vue';
import FileDetailSection from '../../../components/layout/FileDetailSection.vue';
import FileDetailFields from '../../../components/layout/FileDetailFields.vue';
import type { GlobalSearchHit, SearchPattern } from '../../../lib/ipc/search';
import { patternKindLabel } from '../model/searchQuery';
import { formatHitOffset, formatSearchFileSize, hitDetailSegments, patternOfHit, sourceKindLabel } from '../model/searchResults';
import { formatDumpOffset, hexDumpRows, parseHexPairs } from '../model/hexDump';

const props = defineProps<{ hit: GlobalSearchHit; locating?: boolean; patterns?: SearchPattern[] }>();
defineEmits<{ open: [hit: GlobalSearchHit]; close: [] }>();

/** Bytes of context the backend keeps before a hit when it stored no match position. */
const CONTEXT_BYTES_BEFORE = 64;

const pattern = computed(() => patternOfHit(props.hit, props.patterns ?? []));
const infoFields = computed(() => [
  { label: tr('类型'), value: patternKindLabel(props.hit.pattern_kind === 'keyword' ? 'text' : props.hit.pattern_kind, tr) },
  ...(pattern.value?.label ? [{ label: tr('预设'), value: pattern.value.label }] : []),
  { label: tr('模式'), value: props.hit.pattern, mono: props.hit.pattern_kind !== 'keyword', copyable: true },
  { label: tr('偏移'), value: formatHitOffset(props.hit), mono: true, copyable: true },
  { label: tr('编码'), value: props.hit.encoding || tr('原始字节'), mono: Boolean(props.hit.encoding) },
]);
const hashFields = computed(() => [
  { label: 'MD5', value: props.hit.md5, mono: true, copyable: true },
  { label: 'SHA256', value: props.hit.sha256, mono: true, copyable: true },
].filter(field => field.value));
const segments = computed(() => hitDetailSegments(props.hit));

/** A hit kept as bytes, laid out as a hex dump with its bytes marked. */
const dump = computed(() => {
  const hit = props.hit;
  if (hit.pattern_kind !== 'hex' && hit.encoding) return null;
  const bytes = parseHexPairs(hit.context_full);
  if (!bytes?.length) return null;
  const before = hit.match_start !== undefined && hit.match_start !== null
    ? Math.floor(hit.match_start / 3)
    : Math.min(CONTEXT_BYTES_BEFORE, hit.file_offset);
  return hexDumpRows(bytes, hit.file_offset - before, before, before + hit.match_len);
});
</script>

<style scoped src="../../../styles/analysis-detail.css"></style>
<style scoped>
.hex-dump {
  display: flex;
  flex-direction: column;
  gap: 2px;
  max-height: 240px;
  padding: 8px 10px;
  overflow: auto;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  background: var(--surface-primary);
  font-size: 12px;
  line-height: 18px;
}

.hex-row {
  display: flex;
  gap: 16px;
  white-space: pre;
}

.hex-offset {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.hex-bytes {
  display: flex;
  gap: 6px;
}

.hex-cell.split {
  margin-left: 6px;
}

.hex-ascii {
  display: flex;
  color: var(--text-secondary);
}

.hex-cell.matched,
.hex-ascii .matched {
  border-radius: 2px;
  background: var(--sev-warn-tag-bg);
  color: var(--sev-warn-tag-fg);
  font-weight: 600;
}
</style>
