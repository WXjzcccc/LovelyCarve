<template>
  <UiPopover ref="popover" v-model:open="open" :anchor="anchor" :label="tr('范围与选项')" :width="480" align="end">
    <div class="scope-panel">
      <section class="scope-section" data-section="scope">
        <h3 class="ui-section-title">{{ tr('范围') }}</h3>
        <div class="ui-seg scope-modes" role="radiogroup" :aria-label="tr('搜索范围')">
          <button
            v-for="mode in SCOPE_MODES"
            :key="mode.id"
            type="button"
            class="ui-seg-item"
            role="radio"
            :aria-checked="query.scope.mode === mode.id"
            @click="query.scope.mode = mode.id"
          >{{ tr(mode.label) }}</button>
        </div>
        <div v-if="query.scope.mode === 'partitions'" class="scope-body">
          <div v-if="volumesLoading" class="scope-state"><Loader2 :size="13" class="spin" /><span>{{ tr('正在读取分区…') }}</span></div>
          <div v-else-if="volumes.length === 0" class="scope-state">{{ tr('未检测到分区') }}</div>
          <div v-else class="scope-grid">
            <label v-for="volume in volumes" :key="volume.key" class="ui-check scope-volume" :title="volume.key">
              <input v-model="query.scope.partitions" type="checkbox" :value="volume.key" />
              <span class="scope-volume-name">{{ volume.name }}</span>
              <span class="scope-volume-size mono">{{ formatBinaryBytes(volume.size, 1) }}</span>
            </label>
          </div>
        </div>
        <div v-else-if="query.scope.mode === 'tags'" class="scope-body scope-tags">
          <label v-for="tag in FILE_TAGS" :key="tag" class="ui-check">
            <input v-model="query.scope.tags" type="checkbox" :value="tag" />
            <span class="tag-chip" :class="TAG_STYLE[tag]">{{ tr(tag) }}</span>
          </label>
        </div>
        <div v-else-if="query.scope.mode === 'tree'" class="scope-body">
          <ul v-if="query.scope.tree.length" class="scope-tree">
            <li v-for="(item, index) in query.scope.tree" :key="item.nodeId" class="scope-tree-row">
              <FolderTree :size="13" aria-hidden="true" />
              <span class="scope-tree-path mono" :title="item.path">{{ item.path }}</span>
              <button type="button" class="ui-icon-btn sm" :title="tr('移除')" :aria-label="tr('移除 {0}', { 0: item.path })" @click="query.scope.tree.splice(index, 1)"><X :size="12" /></button>
            </li>
          </ul>
          <form class="scope-add" @submit.prevent="addPath">
            <UiSelect v-model="pathVolume" class="scope-add-volume" :options="volumeOptions" :disabled="volumes.length === 0" :aria-label="tr('卷')" />
            <input
              v-model="pathText"
              class="ui-input mono scope-add-path"
              type="text"
              spellcheck="false"
              placeholder="/Users"
              :aria-label="tr('卷内路径')"
              :aria-invalid="pathError ? 'true' : undefined"
              :aria-describedby="pathError ? pathErrorId : undefined"
              @input="pathError = ''"
            />
            <button type="submit" class="ui-btn" :disabled="!pathText.trim() || !pathVolume || resolving">
              <Loader2 v-if="resolving" :size="13" class="spin" /><Plus v-else :size="13" />{{ tr('添加路径') }}
            </button>
          </form>
          <p v-if="pathError" :id="pathErrorId" class="ui-field-error" role="alert">{{ pathError }}</p>
        </div>
      </section>

      <section class="scope-section" data-section="files">
        <h3 class="ui-section-title">{{ tr('文件条件') }}</h3>
        <div class="scope-fields">
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('名称') }}</span>
            <input v-model="query.scope.nameGlob" class="ui-input mono" type="text" spellcheck="false" placeholder="*.db" />
          </label>
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('扩展名') }}</span>
            <input v-model="extensionsText" class="ui-input mono" type="text" spellcheck="false" placeholder="db, sqlite" @change="applyExtensions" @keydown.enter.prevent="applyExtensions" />
          </label>
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('大小下限') }}</span>
            <input v-model="minSizeText" class="ui-input mono" type="text" spellcheck="false" placeholder="1M" :aria-invalid="minSizeInvalid || sizeError ? 'true' : undefined" :aria-describedby="minSizeInvalid || sizeError ? sizeErrorId : undefined" @change="applySize('min')" @keydown.enter.prevent="applySize('min')" />
          </label>
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('大小上限') }}</span>
            <input v-model="maxSizeText" class="ui-input mono" type="text" spellcheck="false" placeholder="100M" :aria-invalid="maxSizeInvalid || sizeError ? 'true' : undefined" :aria-describedby="maxSizeInvalid || sizeError ? sizeErrorId : undefined" @change="applySize('max')" @keydown.enter.prevent="applySize('max')" />
          </label>
        </div>
        <p v-if="minSizeInvalid || maxSizeInvalid || sizeError" :id="sizeErrorId" class="ui-field-error" role="alert">{{ minSizeInvalid || maxSizeInvalid ? tr('不是有效的大小') : sizeError }}</p>
      </section>

      <section class="scope-section" data-section="codepages">
        <h3 class="ui-section-title">{{ tr('编码') }}</h3>
        <div class="scope-pages" role="group" :aria-label="tr('搜索编码')">
          <button
            v-for="page in CODE_PAGES"
            :key="page"
            type="button"
            class="ui-btn sm mono"
            :aria-pressed="query.options.codepages.includes(page)"
            :aria-describedby="fieldErrors.codepages ? codepagesErrorId : undefined"
            @click="toggleCodePage(page)"
          >{{ page }}</button>
        </div>
        <p v-if="fieldErrors.codepages" :id="codepagesErrorId" class="ui-field-error" role="alert">{{ fieldErrors.codepages }}</p>
        <label class="ui-check"><input v-model="query.options.matchCase" type="checkbox" /><span>{{ tr('区分大小写') }}</span></label>
      </section>

      <section class="scope-section" data-section="include">
        <h3 class="ui-section-title">{{ tr('包含') }}</h3>
        <div class="scope-checks">
          <label class="ui-check"><input v-model="query.options.searchDeleted" type="checkbox" /><span>{{ tr('已删除文件') }}</span></label>
          <label class="ui-check" :title="emptySpaceTitle">
            <input v-model="query.options.searchEmptySpace" type="checkbox" :disabled="!emptySpaceAllowed" />
            <span>{{ tr('未分配空间') }}</span>
          </label>
        </div>
      </section>

      <section class="scope-section" data-section="results">
        <h3 class="ui-section-title">{{ tr('结果') }}</h3>
        <div class="scope-checks">
          <label class="ui-check"><input v-model="query.options.stopAfterFirst" type="checkbox" /><span>{{ tr('每个文件只保留首个命中') }}</span></label>
          <label class="ui-check"><input v-model="query.options.calcHash" type="checkbox" /><span>{{ tr('命中文件计算哈希') }}</span></label>
        </div>
      </section>

      <section class="scope-section" data-section="caps">
        <h3 class="ui-section-title">{{ tr('上限') }}</h3>
        <div class="scope-fields">
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('每文件命中上限') }}</span>
            <input v-model.number="query.options.perFileCap" class="ui-input mono" type="number" min="1" step="1" :aria-invalid="fieldErrors.perFileCap ? 'true' : undefined" :aria-describedby="fieldErrors.perFileCap ? perFileErrorId : undefined" />
            <span v-if="fieldErrors.perFileCap" :id="perFileErrorId" class="ui-field-error" role="alert">{{ fieldErrors.perFileCap }}</span>
          </label>
          <label class="ui-field">
            <span class="ui-field-label">{{ tr('总命中上限') }}</span>
            <input v-model.number="query.options.globalCap" class="ui-input mono" type="number" min="1" step="1" :aria-invalid="fieldErrors.globalCap ? 'true' : undefined" :aria-describedby="fieldErrors.globalCap ? globalErrorId : undefined" />
            <span v-if="fieldErrors.globalCap" :id="globalErrorId" class="ui-field-error" role="alert">{{ fieldErrors.globalCap }}</span>
          </label>
        </div>
      </section>
    </div>
  </UiPopover>
</template>

<script setup lang="ts">
import { computed, ref, useId, watch } from 'vue';
import { FolderTree, Loader2, Plus, X } from 'lucide-vue-next';
import { tr } from '../../../composables/useLocale';
import UiPopover from '../../../components/ui/UiPopover.vue';
import UiSelect from '../../../components/ui/UiSelect.vue';
import { fsSourceLocate } from '../../../lib/ipc/fs/query';
import type { ImageId } from '../../../lib/ipc/ids';
import type { SearchCodePage } from '../../../lib/ipc/search';
import { formatBinaryBytes } from '../../../utils/format';
import { FILE_TAGS, TAG_STYLE } from '../../files/model/tags';
import { CODE_PAGES, emptySpaceApplies, formatSizeLimit, parseExtensions, parseSizeInput, type ConditionSection, type ScopeMode, type SearchQuery } from '../model/searchQuery';
import type { SearchVolume } from '../composables/useSearchVolumes';

const props = defineProps<{
  anchor: HTMLElement | null;
  imageId: ImageId;
  query: SearchQuery;
  volumes: SearchVolume[];
  volumesLoading: boolean;
  fieldErrors: { codepages: string | null; perFileCap: string | null; globalCap: string | null; size: string | null };
}>();
const open = defineModel<boolean>('open', { required: true });

const SCOPE_MODES: readonly { id: ScopeMode; label: string }[] = [
  { id: 'image', label: '整个检材' },
  { id: 'partitions', label: '分区' },
  { id: 'tags', label: '标签' },
  { id: 'tree', label: '目录' },
];

const popover = ref<InstanceType<typeof UiPopover> | null>(null);
const pathErrorId = useId();
const sizeErrorId = useId();
const codepagesErrorId = useId();
const perFileErrorId = useId();
const globalErrorId = useId();

// ── Directory scope ──
const pathVolume = ref('');
const pathText = ref('');
const pathError = ref('');
const resolving = ref(false);
const volumeOptions = computed(() => props.volumes.map(volume => ({ value: volume.key, label: volume.name })));
watch(() => props.volumes, volumes => {
  if (!volumes.some(volume => volume.key === pathVolume.value)) pathVolume.value = volumes[0]?.key ?? '';
}, { immediate: true });

/** Resolves a typed path in the chosen volume to its node, which the scope then names. */
async function addPath() {
  const volume = pathVolume.value;
  const typed = pathText.value.trim();
  if (!volume || !typed || resolving.value) return;
  const path = typed.startsWith('/') ? typed : `/${typed}`;
  resolving.value = true;
  pathError.value = '';
  try {
    const located = await fsSourceLocate({ imageId: props.imageId, rootId: volume, path });
    const nodeId = located.file_id ?? located.node_id;
    if (!props.query.scope.tree.some(item => item.nodeId === nodeId)) {
      props.query.scope.tree.push({ nodeId, path: `${volume}:${path}` });
    }
    props.query.scope.mode = 'tree';
    pathText.value = '';
  } catch (error) {
    pathError.value = tr('找不到路径：{0}', { 0: String(error) });
  } finally {
    resolving.value = false;
  }
}

// ── File conditions ──
const extensionsText = ref('');
const minSizeText = ref('');
const maxSizeText = ref('');
const minSizeInvalid = ref(false);
const maxSizeInvalid = ref(false);
const sizeError = computed(() => props.fieldErrors.size);

/** The fields show the query's values whenever the panel opens. */
function syncFields() {
  extensionsText.value = props.query.scope.extensions.join(', ');
  minSizeText.value = props.query.scope.minSize === null ? '' : formatSizeLimit(props.query.scope.minSize);
  maxSizeText.value = props.query.scope.maxSize === null ? '' : formatSizeLimit(props.query.scope.maxSize);
  minSizeInvalid.value = false;
  maxSizeInvalid.value = false;
}
watch(open, value => { if (value) syncFields(); });
watch(() => [props.query.scope.extensions.join(), props.query.scope.minSize, props.query.scope.maxSize], () => {
  if (!open.value) syncFields();
});

function applyExtensions() {
  props.query.scope.extensions = parseExtensions(extensionsText.value);
  extensionsText.value = props.query.scope.extensions.join(', ');
}

function applySize(edge: 'min' | 'max') {
  const text = edge === 'min' ? minSizeText.value : maxSizeText.value;
  const bytes = parseSizeInput(text.replace(/,/g, ''));
  const invalid = bytes === undefined;
  if (edge === 'min') minSizeInvalid.value = invalid;
  else maxSizeInvalid.value = invalid;
  if (invalid) return;
  if (edge === 'min') props.query.scope.minSize = bytes;
  else props.query.scope.maxSize = bytes;
}

// ── Options ──
function toggleCodePage(page: SearchCodePage) {
  const pages = props.query.options.codepages;
  const index = pages.indexOf(page);
  if (index >= 0) pages.splice(index, 1);
  else pages.push(page);
}

const emptySpaceAllowed = computed(() => emptySpaceApplies(props.query.scope));
const emptySpaceTitle = computed(() => (emptySpaceAllowed.value ? undefined : tr('标签、目录范围和文件条件只搜索文件')));

/** Opens the panel at the section a condition chip names. */
function focusSection(section: ConditionSection) {
  open.value = true;
  popover.value?.focusWithin(`[data-section="${section}"]`);
}

defineExpose({ focusSection });
</script>

<style scoped>
.scope-panel {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.scope-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.scope-modes {
  align-self: flex-start;
}

.scope-body {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.scope-state {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--text-secondary);
  font-size: 12px;
}

.scope-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
  gap: 6px 16px;
}

.scope-volume {
  min-width: 0;
}

.scope-volume-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.scope-volume-size {
  flex-shrink: 0;
  color: var(--text-secondary);
  font-size: 11px;
}

.scope-tags {
  flex-direction: row;
  flex-wrap: wrap;
  gap: 8px 16px;
}

.tag-chip {
  padding: 1px 8px;
  border-radius: var(--radius-sm);
  font-size: 11px;
}

.tag-chip.crit { border: 1px solid var(--sev-critical-border); background: var(--sev-critical-bg); color: var(--sev-critical-fg); }
.tag-chip.warn { border: 1px solid var(--sev-warn-border); background: var(--sev-warn-bg); color: var(--sev-warn-fg); }
.tag-chip.ok { border: 1px solid var(--sev-success-border); background: var(--sev-success-bg); color: var(--sev-success-fg); }

.scope-tree {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.scope-tree-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 28px;
  padding: 0 4px 0 8px;
  border-radius: var(--radius-md);
  background: var(--surface-primary);
  color: var(--text-secondary);
}

.scope-tree-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  color: var(--text-primary);
  font-size: 12px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.scope-add {
  display: flex;
  align-items: center;
  gap: 6px;
}

.scope-add-volume {
  flex-shrink: 0;
  max-width: 160px;
}

.scope-add-path {
  flex: 1;
  min-width: 0;
}

.scope-fields {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px 12px;
}

.scope-pages {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.scope-checks {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 20px;
}
</style>
